//! The package settings (`NOTIFICATIONS_*`, the PHP twin's `config/notifications.php`). Every
//! duration is ISO-8601 (`PT5M`, `P1D`), every time a local `HH:MM`; the PHP ranges are checked
//! when the application boots.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use laravel::config::Section;
use package_toolkit_for_rust_laravel::config::Ranged;

use crate::enums::{DigestFrequency, MailStrategy};
use crate::time::{Duration, QuietHours, is_time, weekday, zone};

/// A list of whole seconds (`60,300,900`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backoff(pub Vec<i64>);

impl FromStr for Backoff {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let seconds: Option<Vec<i64>> = value
            .split(',')
            .map(|part| part.trim().parse::<i64>().ok().filter(|seconds| *seconds >= 1))
            .collect();
        match seconds {
            Some(seconds) if !seconds.is_empty() => Ok(Self(seconds)),
            _ => Err(format!(
                "expected a non-empty list of seconds such as 60,300,900, got [{value}]"
            )),
        }
    }
}

impl From<&str> for Backoff {
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(backoff) => backoff,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

impl fmt::Display for Backoff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        formatter.write_str(&parts.join(","))
    }
}

macro_rules! from_value_str {
    ($name:ty) => {
        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match <$name>::from_value(value) {
                    Some(case) => case,
                    None => panic!("the default `{value}` is invalid"),
                }
            }
        }

        impl FromStr for $name {
            type Err = String;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                <$name>::from_value(value.trim()).ok_or_else(|| {
                    format!(
                        "expected one of {}, got [{value}]",
                        <$name>::ALL
                            .iter()
                            .map(|case| case.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
            }
        }
    };
}

from_value_str!(MailStrategy);
from_value_str!(DigestFrequency);

/// The package settings.
// One switch per PHP config flag: the twin's settings, one to one.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Section)]
pub struct NotificationsConfig {
    /// Run the package migrations (off when the host copies them).
    #[env("NOTIFICATIONS_RUN_MIGRATIONS", default = true)]
    pub run_migrations: bool,
    /// The key type of users (recipients, actors, acknowledgers): `bigint`, `uuid` or `ulid`, the
    /// type this build stores (the `uuid-keys` / `ulid-keys` feature). Must equal
    /// `OPTIONS_KEY_TYPE`; the features keep the two builds in step.
    #[env("NOTIFICATIONS_KEY_TYPE", default = "bigint")]
    pub key_type: String,
    /// The subject key type; blank follows `key_type` (the `*-subject-keys` features).
    #[env("NOTIFICATIONS_SUBJECT_KEY_TYPE", default = "")]
    pub subject_key_type: String,
    /// The context-model key type; blank follows `key_type` (the `*-context-keys` features).
    #[env("NOTIFICATIONS_CONTEXT_KEY_TYPE", default = "")]
    pub context_key_type: String,
    /// The package tables' own key type (the `uuid-ids` / `ulid-ids` features).
    #[env("NOTIFICATIONS_PRIMARY_KEY_TYPE", default = "bigint")]
    pub primary_key_type: String,
    /// The app timezone calendar offsets and default quiet hours use (PHP `app.timezone`).
    #[env("APP_TIMEZONE", default = "UTC")]
    pub app_timezone: String,

    /// Queue mail, fan-out and digests (off: they run inline).
    #[env("NOTIFICATIONS_QUEUE_ENABLED", default = true)]
    pub queue_enabled: bool,
    /// The queue connection.
    #[env("NOTIFICATIONS_QUEUE_CONNECTION", default = "")]
    pub queue_connection: String,
    /// The queue name.
    #[env("NOTIFICATIONS_QUEUE_NAME", default = "")]
    pub queue_name: String,
    /// Fan out to a job above this many recipients.
    #[env("NOTIFICATIONS_FAN_OUT_QUEUE_ABOVE", default = "50")]
    pub fan_out_queue_above: Ranged<1, 1_000_000>,
    /// Recipients per fan-out job.
    #[env("NOTIFICATIONS_FAN_OUT_CHUNK", default = "100")]
    pub fan_out_chunk: Ranged<1, 10_000>,

    /// How long idempotency receipts are kept.
    #[env("NOTIFICATIONS_IDEMPOTENCY_TTL", default = "P30D")]
    pub idempotency_ttl: Duration,

    /// Inbox page size.
    #[env("NOTIFICATIONS_INBOX_PER_PAGE", default = "20")]
    pub per_page: Ranged<1, 1000>,
    /// The largest page a client may ask for.
    #[env("NOTIFICATIONS_INBOX_MAX_PER_PAGE", default = "100")]
    pub max_per_page: Ranged<1, 1000>,
    /// The largest `data` a send may carry, in bytes.
    #[env("NOTIFICATIONS_INBOX_MAX_DATA_BYTES", default = "16384")]
    pub max_data_bytes: Ranged<256, 1_048_576>,
    /// Re-check access when items are read.
    #[env("NOTIFICATIONS_INBOX_RECHECK", default = false)]
    pub recheck_on_read: bool,
    /// What happens to items when their subject is deleted: `keep`, `archive` or `delete`.
    #[env("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", default = "keep")]
    pub on_subject_deleted: String,

    /// Whether users may switch the inbox channel off.
    #[env("NOTIFICATIONS_PREFERENCES_INBOX_MUTABLE", default = false)]
    pub inbox_mutable: bool,
    /// The cache store for the preferences lock.
    #[env("NOTIFICATIONS_LOCK_STORE", default = "")]
    pub lock_store: String,
    /// How long the preferences lock is held at most, in seconds.
    #[env("NOTIFICATIONS_PREFERENCES_LOCK_SECONDS", default = "10")]
    pub lock_seconds: Ranged<1, 300>,

    /// The default mail strategy.
    #[env("NOTIFICATIONS_MAIL_STRATEGY", default = "leading")]
    pub mail_strategy: MailStrategy,
    /// Sensitive types send a minimal mail.
    #[env("NOTIFICATIONS_MAIL_MINIMAL_FOR_SENSITIVE", default = true)]
    pub minimal_for_sensitive: bool,
    /// The preferences page linked from every mail footer.
    #[env("NOTIFICATIONS_PREFERENCES_URL", default = "")]
    pub preferences_url: String,
    /// Mail attempts before a delivery fails.
    #[env("NOTIFICATIONS_MAIL_MAX_ATTEMPTS", default = "3")]
    pub max_attempts: Ranged<1, 20>,
    /// Seconds between attempts.
    #[env("NOTIFICATIONS_MAIL_BACKOFF", default = "60,300,900")]
    pub backoff: Backoff,
    /// How long a claimed delivery is held before it is retried.
    #[env("NOTIFICATIONS_MAIL_LEASE", default = "PT10M")]
    pub mail_lease: Duration,
    /// Add `List-Unsubscribe` headers and serve the unsubscribe routes.
    #[env("NOTIFICATIONS_LIST_UNSUBSCRIBE", default = false)]
    pub list_unsubscribe: bool,
    /// How long an unsubscribe link works (blank: forever).
    #[env("NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL", default = "")]
    pub list_unsubscribe_ttl: String,
    /// Rate-limit mail.
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT", default = false)]
    pub rate_limit: bool,
    /// Mails per recipient per window (blank: no cap).
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX", default = "20")]
    pub rate_limit_per_recipient_max: String,
    /// The per-recipient window.
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_PER", default = "PT1H")]
    pub rate_limit_per_recipient_per: Duration,
    /// Mails per context per window (blank: no cap).
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_CONTEXT_MAX", default = "")]
    pub rate_limit_per_context_max: String,
    /// The per-context window.
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_CONTEXT_PER", default = "PT1H")]
    pub rate_limit_per_context_per: Duration,
    /// What a limited mail does: `defer` or `skip`.
    #[env("NOTIFICATIONS_MAIL_RATE_LIMIT_WHEN_LIMITED", default = "defer")]
    pub rate_limit_when_limited: String,

    /// Honour quiet hours.
    #[env("NOTIFICATIONS_QUIET_HOURS", default = true)]
    pub quiet_hours_enabled: bool,
    /// Default quiet hours (`22:00-07:00`; blank: none).
    #[env("NOTIFICATIONS_QUIET_HOURS_DEFAULT", default = "")]
    pub quiet_hours_default: String,
    /// The user attribute holding a timezone (blank: none).
    #[env("NOTIFICATIONS_TIMEZONE_ATTRIBUTE", default = "timezone")]
    pub timezone_attribute: String,

    /// The default digest frequency.
    #[env("NOTIFICATIONS_DIGEST_DEFAULT", default = "off")]
    pub digest_default: DigestFrequency,
    /// The default digest time.
    #[env("NOTIFICATIONS_DIGEST_TIME", default = "08:00")]
    pub digest_time: String,
    /// The weekly digest's day.
    #[env("NOTIFICATIONS_DIGEST_WEEKLY_DAY", default = "monday")]
    pub digest_weekly_day: String,
    /// Items listed in a digest.
    #[env("NOTIFICATIONS_DIGEST_MAX_ITEMS", default = "50")]
    pub digest_max_items: Ranged<1, 1000>,
    /// How long a claimed digest is held.
    #[env("NOTIFICATIONS_DIGEST_LEASE", default = "PT15M")]
    pub digest_lease: Duration,

    /// How late a reminder may still fire.
    #[env("NOTIFICATIONS_REMINDERS_MAX_LATENESS", default = "P1D")]
    pub max_lateness: Duration,
    /// Reminders fired per sweep.
    #[env("NOTIFICATIONS_REMINDERS_BATCH", default = "500")]
    pub reminder_batch: Ranged<1, 10_000>,
    /// How long a claimed reminder is held.
    #[env("NOTIFICATIONS_REMINDERS_LEASE", default = "PT10M")]
    pub reminder_lease: Duration,

    /// The routes' prefix.
    #[env("NOTIFICATIONS_ROUTES_PREFIX", default = "notifications")]
    pub routes_prefix: String,

    /// Prune inbox items older than this.
    #[env("NOTIFICATIONS_PRUNE_INBOX_AFTER", default = "P180D")]
    pub prune_inbox_after: Duration,
    /// Prune finished deliveries older than this.
    #[env("NOTIFICATIONS_PRUNE_DELIVERIES_AFTER", default = "P30D")]
    pub prune_deliveries_after: Duration,
    /// Prune finished digest runs older than this.
    #[env("NOTIFICATIONS_PRUNE_DIGEST_RUNS_AFTER", default = "P90D")]
    pub prune_digest_runs_after: Duration,
    /// Prune finished reminders older than this.
    #[env("NOTIFICATIONS_PRUNE_REMINDERS_AFTER", default = "P90D")]
    pub prune_reminders_after: Duration,
}

/// A mail rate limit: `max` mails per `per_seconds`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailRateLimit {
    /// The cap.
    pub max: i64,
    /// The window, in seconds.
    pub per_seconds: i64,
}

/// The framework configuration, when an application context is active (never panics).
pub(crate) fn framework() -> Option<Arc<laravel::config::Config>> {
    laravel::context::Context::current().map(|_| laravel::config())
}

fn min_seconds(name: &str, duration: &Duration, min: i64) -> Result<(), String> {
    if duration.total_seconds() < min {
        return Err(format!(
            "[{name}] must be a duration of at least {min} seconds, [{duration}] given."
        ));
    }
    Ok(())
}

impl NotificationsConfig {
    /// The current settings, or the defaults outside an application context.
    #[must_use]
    pub fn current() -> Self {
        framework().map_or_else(Self::default, |config| config.section::<Self>().clone())
    }

    /// The default page size, at most the largest page.
    #[must_use]
    pub fn per_page(&self) -> i64 {
        self.per_page.get().min(self.max_per_page.get())
    }

    /// The default quiet hours.
    #[must_use]
    pub fn default_quiet_hours(&self) -> Option<QuietHours> {
        let (start, end) = self.quiet_hours_default.trim().split_once('-')?;
        QuietHours::new(start.trim(), end.trim())
    }

    /// The unsubscribe link lifetime.
    #[must_use]
    pub fn list_unsubscribe_ttl(&self) -> Option<Duration> {
        Duration::iso(self.list_unsubscribe_ttl.trim())
    }

    /// The per-recipient mail cap.
    #[must_use]
    pub fn rate_limit_per_recipient(&self) -> Option<MailRateLimit> {
        rate_limit(&self.rate_limit_per_recipient_max, &self.rate_limit_per_recipient_per)
    }

    /// The per-context mail cap.
    #[must_use]
    pub fn rate_limit_per_context(&self) -> Option<MailRateLimit> {
        rate_limit(&self.rate_limit_per_context_max, &self.rate_limit_per_context_per)
    }

    /// The preferences url, or `None`.
    #[must_use]
    pub fn preferences_url(&self) -> Option<String> {
        crate::mail::safe_url(Some(self.preferences_url.trim()))
    }

    /// The app timezone.
    #[must_use]
    pub fn app_zone(&self) -> laravel::time::tz::TimeZone {
        crate::time::zone_or_utc(self.app_timezone.trim())
    }

    /// Checks every value against the PHP twin's ranges.
    // One check per setting, in the PHP config's order.
    #[allow(clippy::too_many_lines)]
    pub fn validate(&self) -> Result<(), String> {
        let users = key_type(
            "NOTIFICATIONS_KEY_TYPE",
            &self.key_type,
            "bigint",
            crate::host_key_type(),
            "keys",
        )?;
        key_type(
            "NOTIFICATIONS_SUBJECT_KEY_TYPE",
            &self.subject_key_type,
            users,
            crate::subject_key_type(),
            "subject-keys",
        )?;
        key_type(
            "NOTIFICATIONS_CONTEXT_KEY_TYPE",
            &self.context_key_type,
            users,
            crate::context_key_type(),
            "context-keys",
        )?;
        key_type(
            "NOTIFICATIONS_PRIMARY_KEY_TYPE",
            &self.primary_key_type,
            "bigint",
            crate::primary_key_type(),
            "ids",
        )?;
        if zone(self.app_timezone.trim()).is_none() {
            return Err(format!(
                "[APP_TIMEZONE] must be a timezone, [{}] given.",
                self.app_timezone
            ));
        }
        min_seconds("NOTIFICATIONS_IDEMPOTENCY_TTL", &self.idempotency_ttl, 60)?;
        min_seconds("NOTIFICATIONS_MAIL_LEASE", &self.mail_lease, 60)?;
        min_seconds("NOTIFICATIONS_DIGEST_LEASE", &self.digest_lease, 60)?;
        min_seconds("NOTIFICATIONS_REMINDERS_MAX_LATENESS", &self.max_lateness, 60)?;
        min_seconds("NOTIFICATIONS_REMINDERS_LEASE", &self.reminder_lease, 60)?;
        for (name, duration) in [
            ("NOTIFICATIONS_PRUNE_INBOX_AFTER", &self.prune_inbox_after),
            ("NOTIFICATIONS_PRUNE_DELIVERIES_AFTER", &self.prune_deliveries_after),
            ("NOTIFICATIONS_PRUNE_DIGEST_RUNS_AFTER", &self.prune_digest_runs_after),
            ("NOTIFICATIONS_PRUNE_REMINDERS_AFTER", &self.prune_reminders_after),
        ] {
            min_seconds(name, duration, 3600)?;
        }
        if self.per_page.get() > self.max_per_page.get() {
            return Err("[NOTIFICATIONS_INBOX_PER_PAGE] must be at most NOTIFICATIONS_INBOX_MAX_PER_PAGE.".to_owned());
        }
        if !["keep", "archive", "delete"].contains(&self.on_subject_deleted.as_str()) {
            return Err(format!(
                "[NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED] must be one of keep, archive, delete, [{}] given.",
                self.on_subject_deleted
            ));
        }
        if !["defer", "skip"].contains(&self.rate_limit_when_limited.as_str()) {
            return Err(format!(
                "[NOTIFICATIONS_MAIL_RATE_LIMIT_WHEN_LIMITED] must be one of defer, skip, [{}] given.",
                self.rate_limit_when_limited
            ));
        }
        for (name, max) in [
            (
                "NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX",
                &self.rate_limit_per_recipient_max,
            ),
            (
                "NOTIFICATIONS_MAIL_RATE_LIMIT_PER_CONTEXT_MAX",
                &self.rate_limit_per_context_max,
            ),
        ] {
            let max = max.trim();
            if !max.is_empty() && !matches!(max.parse::<i64>(), Ok(1..=1_000_000)) {
                return Err(format!(
                    "[{name}] must be a whole number between 1 and 1000000, [{max}] given."
                ));
            }
        }
        min_seconds(
            "NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_PER",
            &self.rate_limit_per_recipient_per,
            1,
        )?;
        min_seconds(
            "NOTIFICATIONS_MAIL_RATE_LIMIT_PER_CONTEXT_PER",
            &self.rate_limit_per_context_per,
            1,
        )?;
        let ttl = self.list_unsubscribe_ttl.trim();
        if !ttl.is_empty() {
            let duration = Duration::iso(ttl).ok_or_else(|| {
                format!(
                    "[NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL] must be an ISO-8601 duration such as P30D, [{ttl}] given."
                )
            })?;
            min_seconds("NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL", &duration, 3600)?;
        }
        let quiet = self.quiet_hours_default.trim();
        if !quiet.is_empty() && self.default_quiet_hours().is_none() {
            return Err(format!(
                "[NOTIFICATIONS_QUIET_HOURS_DEFAULT] must be two different HH:MM times such as 22:00-07:00, [{quiet}] given."
            ));
        }
        if !is_time(&self.digest_time) {
            return Err(format!(
                "[NOTIFICATIONS_DIGEST_TIME] must be a time such as 08:00, [{}] given.",
                self.digest_time
            ));
        }
        if weekday(&self.digest_weekly_day).is_none() {
            return Err(format!(
                "[NOTIFICATIONS_DIGEST_WEEKLY_DAY] must be a weekday such as monday, [{}] given.",
                self.digest_weekly_day
            ));
        }
        let prefix = self.routes_prefix.trim().trim_matches('/');
        if prefix.is_empty() {
            return Err("[NOTIFICATIONS_ROUTES_PREFIX] must not be empty.".to_owned());
        }
        Ok(())
    }
}

fn rate_limit(max: &str, per: &Duration) -> Option<MailRateLimit> {
    let max = max
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|max| (1..=1_000_000).contains(max))?;
    Some(MailRateLimit {
        max,
        per_seconds: per.total_seconds().max(1),
    })
}

/// A key-type setting (PHP `KeyType::fromConfig`: trimmed, any case, blank = `blank`), which must
/// be the type this build stores. Returns the type it names.
fn key_type(
    name: &str,
    value: &str,
    blank: &'static str,
    built: &'static str,
    axis: &str,
) -> Result<&'static str, String> {
    let named = match value.trim().to_ascii_lowercase().as_str() {
        "" => blank,
        "bigint" => "bigint",
        "uuid" => "uuid",
        "ulid" => "ulid",
        _ => {
            return Err(format!(
                "[{name}] must be one of bigint, uuid or ulid, [{value}] given."
            ));
        }
    };
    if named != built {
        // `keys` and `ids` have no bigint feature: bigint is the build without theirs.
        let feature = if named == "bigint" && matches!(axis, "keys" | "ids") {
            format!("turn the `uuid-{axis}` / `ulid-{axis}` feature off")
        } else {
            format!("enable the `{named}-{axis}` feature")
        };
        return Err(format!(
            "[{name}] is \"{named}\", but this build stores {built} keys: {feature} (or set [{name}] to \"{built}\")."
        ));
    }
    Ok(named)
}
