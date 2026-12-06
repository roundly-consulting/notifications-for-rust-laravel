//! The console commands (PHP `SweepCommand`, `PruneCommand`, `TypesCommand`, `DoctorCommand`,
//! `SyncRemindersCommand`, `InstallCommand`), same names, arguments and output lines.

use laravel::console::{Console, command};

use crate::config::{NotificationsConfig, framework};
use crate::data::SWEEP_PARTS;
use crate::host::HostModels;
use crate::types::{TypeRegistry, window_of};

/// Release due mail, send due digests, fire due reminders and escalations, expire stale claims
#[command("notifications:sweep")]
pub async fn sweep(
    /// A comma-separated subset of claims, deliveries, digests, reminders, escalations
    #[arg(long)]
    only: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let parts: Option<Vec<String>> = only
        .filter(|only| !only.trim().is_empty())
        .map(|only| only.split(',').map(|part| part.trim().to_owned()).collect());
    if let Some(parts) = &parts
        && parts.iter().any(|part| !SWEEP_PARTS.contains(&part.as_str()))
    {
        console.error(format!("Unknown part. Use: {}.", SWEEP_PARTS.join(", ")));
        return Ok(2);
    }
    let report = crate::notifications().await?.sweep(parts.as_deref()).await?;
    console.info(format!(
        "Deliveries: {}, digests: {}, reminders: {}, escalations: {}, expired claims: {}.",
        report.deliveries, report.digests, report.reminders, report.escalations, report.expired
    ));
    Ok(0)
}

/// Print the setup steps (the migrations run with the app; Laravel Rust has nothing to publish)
#[command("notifications:install")]
pub async fn install(console: &mut Console) -> laravel::Result<u8> {
    console.info("The notifications migrations run with your app (NOTIFICATIONS_RUN_MIGRATIONS=true).");
    console.line("");
    console.line("Next steps:");
    console.line("  1. laravel migrate (options-for-rust-laravel's migration too, for preferences)");
    console.line("  2. Schedule the sweep and the prune (your Application::configure()):");
    console.line("     .with_schedule(|schedule, _| {");
    console.line("         schedule.command(\"notifications:sweep\").every_minute();");
    console.line("         schedule.command(\"notifications:prune\").daily();");
    console.line("     })");
    console.line(
        "  3. Implement NotificationModel and ReceivesNotifications on your User and register it with \
         .model::<User>(); reminder subjects with .reminder_subject::<M>().",
    );
    console.line("  4. Register your types with .kind(...) and run laravel notifications:doctor.");
    Ok(0)
}

/// Delete old read and archived inbox items, finished deliveries, digest runs, reminders and receipts
#[command("notifications:prune")]
pub async fn prune(console: &mut Console) -> laravel::Result<u8> {
    let report = crate::notifications().await?.prune().await?;
    console.info(format!(
        "Pruned {} row(s): inbox items {}, deliveries {}, digest runs {}, reminders {}, receipts {}.",
        report.total(),
        report.inbox_items,
        report.deliveries,
        report.digest_runs,
        report.reminders,
        report.receipts
    ));
    Ok(0)
}

/// List the registered notification types
#[command("notifications:types")]
pub async fn types(console: &mut Console) -> laravel::Result<u8> {
    let rows: Vec<[String; 7]> = TypeRegistry::current()
        .await
        .all()
        .iter()
        .map(|kind| {
            let flags: Vec<&str> = [
                kind.mandatory().then_some("mandatory"),
                kind.digestible().then_some("digestible"),
            ]
            .into_iter()
            .flatten()
            .collect();
            [
                kind.key().to_owned(),
                kind.category(),
                kind.channels()
                    .iter()
                    .map(|channel| channel.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                kind.priority().as_str().to_owned(),
                flags.join(", "),
                window_of(kind.as_ref())
                    .ok()
                    .flatten()
                    .map_or_else(|| "-".to_owned(), |window| window.to_iso()),
                kind.reminders().len().to_string(),
            ]
        })
        .collect();
    if rows.is_empty() {
        console.warn("No notification types are registered.");
        return Ok(0);
    }
    console.table(
        [
            "Key",
            "Category",
            "Channels",
            "Priority",
            "Flags",
            "Window",
            "Reminder rules",
        ],
        rows,
    );
    Ok(0)
}

/// One doctor finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Finding {
    pub(crate) level: &'static str,
    pub(crate) message: String,
}

/// The setup checks (PHP `Doctor::run`, minus what has no Rust meaning: options key types,
/// interop, the auth user model).
pub(crate) async fn findings() -> Vec<Finding> {
    let config = NotificationsConfig::current();
    let mut findings = Vec::new();
    let mut push = |level, message: String| findings.push(Finding { level, message });
    if config.queue_enabled && config.queue_connection.trim() == "sync" {
        push(
            "info",
            "The queue connection is sync: mail, digests and fan-out run inline.".to_owned(),
        );
    }
    let url = framework().map_or_else(String::new, |framework| framework.app.url.clone());
    if config.list_unsubscribe && !url.to_ascii_lowercase().starts_with("https://") {
        push(
            "warning",
            "List-Unsubscribe is on, but unsubscribe links are not https: mail gets List-Unsubscribe without the one-click \
             List-Unsubscribe-Post header (RFC 8058). Set an https APP_URL."
                .to_owned(),
        );
    }
    if let Err(problem) = config.validate() {
        push("error", problem);
    }
    let models = HostModels::current().await;
    if models.morphs().is_empty() {
        push(
            "error",
            "No host model is registered: register your user model with NotificationsServiceProvider::new().model::<User>().".to_owned(),
        );
    }
    for kind in TypeRegistry::current().await.all() {
        if let Some(subject) = kind.subject()
            && !models.has(subject)
        {
            push(
                "error",
                format!(
                    "Type [{}]: its subject [{subject}] is not a registered host model.",
                    kind.key()
                ),
            );
        } else if let Some(subject) = kind.subject()
            && !models.has_policy(subject)
        {
            push(
                "warning",
                format!(
                    "Type [{}]: {subject} has no policy registered (NotificationsServiceProvider::policy) — unless the type \
                     writes its own can_access, the first send fails.",
                    kind.key()
                ),
            );
        }
    }
    push(
        "info",
        "Schedule: schedule.command(\"notifications:sweep\").every_minute();".to_owned(),
    );
    findings
}

/// Check the notifications setup
#[command("notifications:doctor")]
pub async fn doctor(console: &mut Console) -> laravel::Result<u8> {
    let mut errors = 0;
    for finding in findings().await {
        match finding.level {
            "error" => {
                errors += 1;
                console.error(format!("✗ {}", finding.message));
            }
            "warning" => console.warn(format!("! {}", finding.message)),
            _ => console.line(format!("· {}", finding.message)),
        }
    }
    if errors == 0 {
        console.info("No problems found.");
        return Ok(0);
    }
    Ok(1)
}

/// Schedule reminders for subjects that existed before their type was added
#[command("notifications:reminders:sync")]
pub async fn sync_reminders(
    /// A type key; every type with reminder rules when omitted
    kind: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let keys: Vec<String> = match kind.filter(|kind| !kind.is_empty()) {
        Some(kind) => vec![kind],
        None => TypeRegistry::current()
            .await
            .all()
            .iter()
            .filter(|kind| !kind.reminders().is_empty())
            .map(|kind| kind.key().to_owned())
            .collect(),
    };
    let api = crate::notifications().await?;
    for key in keys {
        let count = api.backfill_reminders(&key).await?;
        console.info(format!("{key}: {count} subject(s) synced."));
    }
    Ok(0)
}
