//! Per-user preferences, stored through options under the PHP twin's keys
//! (`notifications.channels`, `.digest`, `.quiet_hours`, `.timezone`), and what they mean for a
//! send: effective channels, locked channels, digests, quiet hours and the timezone.

use std::collections::BTreeMap;
use std::future::Future;

use laravel::time::ToSpan;
use options_for_rust_laravel::{Setting, without_authorization};
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::config::NotificationsConfig;
use crate::enums::{Channel, DigestFrequency};
use crate::error::{NotificationsError, Result};
use crate::host::{Host, identity};
use crate::keys;
use crate::time::{QuietHours, is_time};
use crate::types::{NotificationType, TypeDefinition, TypeRegistry};

/// The channel map (`{"types": {key: {channel: bool}}, "categories": {…}}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ChannelPreferences;

impl Setting for ChannelPreferences {
    const KEY: &'static str = "notifications.channels";
    type Value = Value;

    fn default_value() -> Option<Value> {
        Some(json!([]))
    }
}

/// The digest (`{"frequency": "daily", "time": "07:30"}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DigestPreference;

impl Setting for DigestPreference {
    const KEY: &'static str = "notifications.digest";
    type Value = Value;
}

/// Quiet hours (`{"start": "22:00", "end": "07:00"}`).
#[derive(Debug, Clone, Copy, Default)]
pub struct QuietHoursPreference;

impl Setting for QuietHoursPreference {
    const KEY: &'static str = "notifications.quiet_hours";
    type Value = Value;
}

/// The timezone (`Europe/Bratislava`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TimezonePreference;

impl Setting for TimezonePreference {
    const KEY: &'static str = "notifications.timezone";
    type Value = String;
}

/// A channel map: overrides per type and per category.
pub type ChannelMap = BTreeMap<String, BTreeMap<String, BTreeMap<String, bool>>>;

/// The digest preference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DigestPreferenceData {
    /// How often.
    pub frequency: DigestFrequency,
    /// At what local time (`None`: the configured time).
    pub time: Option<String>,
}

/// One channel of one type on a settings screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChannelPreference {
    /// The channel.
    pub channel: Channel,
    /// Whether it is on for the user.
    pub enabled: bool,
    /// Whether it is on by default.
    pub default: bool,
    /// Whether it can't be switched off.
    pub locked: bool,
}

/// One type's row on a settings screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreferenceRow {
    /// The type.
    pub kind: TypeDefinition,
    /// Its channels.
    pub channels: Vec<ChannelPreference>,
}

/// A user's whole settings screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreferencesOverview {
    /// The matrix.
    pub rows: Vec<PreferenceRow>,
    /// The digest.
    pub digest: DigestPreferenceData,
    /// Quiet hours.
    pub quiet_hours: Option<QuietHours>,
    /// The resolved timezone.
    pub timezone: String,
}

/// Several preference changes at once, all or nothing (PHP `PreferencesUpdate`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreferencesUpdate {
    /// Per type: channel → on/off.
    pub channels: BTreeMap<String, BTreeMap<String, bool>>,
    /// Per category: channel → on/off.
    pub categories: BTreeMap<String, BTreeMap<String, bool>>,
    /// The digest.
    pub digest: Option<DigestPreferenceData>,
    /// Quiet hours (`Some(None)` clears them).
    pub quiet_hours: Option<Option<QuietHours>>,
    /// The timezone (`Some(None)` clears it).
    pub timezone: Option<Option<String>>,
}

/// Resolves a recipient's timezone (PHP `ResolvesTimezone`); bind your own in `with_services`.
#[async_trait]
pub trait ResolvesTimezone: Send + Sync + 'static {
    /// The timezone name.
    async fn timezone(&self, recipient: &Host) -> Result<String>;
}

/// The default: the model's own, the stored preference, the configured attribute, the app's.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultTimezoneResolver;

#[async_trait]
impl ResolvesTimezone for DefaultTimezoneResolver {
    async fn timezone(&self, recipient: &Host) -> Result<String> {
        let config = NotificationsConfig::current();
        let attribute = config.timezone_attribute.trim();
        let attribute = (!attribute.is_empty())
            .then(|| {
                recipient
                    .attributes()
                    .get(attribute)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten();
        let candidates = [
            recipient.timezone(),
            stored_timezone(&recipient.reference()).await?,
            attribute,
        ];
        for candidate in candidates.into_iter().flatten() {
            if !candidate.is_empty() && valid_timezone(&candidate) {
                return Ok(candidate);
            }
        }
        let app = config.app_timezone.trim();
        Ok(if valid_timezone(app) {
            app.to_owned()
        } else {
            "UTC".to_owned()
        })
    }
}

/// Whether `name` is a timezone: `UTC` or a name of PHP's
/// `DateTimeZone::listIdentifiers(ALL_WITH_BC)`, spelled exactly (the toolkit's copy of PHP's list,
/// so `US/Eastern` passes on any host and `europe/london` never does).
#[must_use]
pub fn valid_timezone(name: &str) -> bool {
    package_toolkit_for_rust_laravel::timezone::is_valid_with_bc(name)
}

/// The recipient's timezone through the bound resolver.
pub async fn timezone_of(recipient: &Host) -> Result<String> {
    match package_toolkit_for_rust_laravel::app::resolve::<dyn ResolvesTimezone>().await {
        Ok(resolver) => resolver.timezone(recipient).await,
        Err(_) => DefaultTimezoneResolver.timezone(recipient).await,
    }
}

async fn read<O: Setting>(owner: &ModelRef) -> Result<Option<O::Value>> {
    let context = O::scoped(Some(owner.clone()));
    Ok(without_authorization(async move { context.get().await }).await?)
}

/// The normalised channel map of `user`.
pub async fn channel_map(user: &ModelRef) -> Result<ChannelMap> {
    Ok(normalise_map(read::<ChannelPreferences>(user).await?.as_ref()))
}

/// A stored map, keeping only well-formed entries (PHP `normaliseMap`).
#[must_use]
pub fn normalise_map(map: Option<&Value>) -> ChannelMap {
    let mut result: ChannelMap = BTreeMap::new();
    result.insert("types".to_owned(), BTreeMap::new());
    result.insert("categories".to_owned(), BTreeMap::new());
    let Some(Value::Object(map)) = map else { return result };
    for scope in ["types", "categories"] {
        let Some(Value::Object(entries)) = map.get(scope) else {
            continue;
        };
        for (key, channels) in entries {
            let Value::Object(channels) = channels else { continue };
            for (channel, enabled) in channels {
                if let (Some(_), Value::Bool(enabled)) = (Channel::from_value(channel), enabled) {
                    result
                        .entry(scope.to_owned())
                        .or_default()
                        .entry(key.clone())
                        .or_default()
                        .insert(channel.clone(), *enabled);
                }
            }
        }
    }
    result
}

/// The map as stored (PHP `json_encode`: an empty scope is `[]`).
#[must_use]
pub fn stored_map(map: &ChannelMap) -> Value {
    let scope = |name: &str| match map.get(name) {
        Some(entries) if !entries.is_empty() => {
            let object: Map<String, Value> = entries
                .iter()
                .map(|(key, channels)| {
                    let channels: Map<String, Value> = channels
                        .iter()
                        .map(|(channel, on)| (channel.clone(), Value::Bool(*on)))
                        .collect();
                    (key.clone(), Value::Object(channels))
                })
                .collect();
            Value::Object(object)
        }
        _ => json!([]),
    };
    json!({"types": scope("types"), "categories": scope("categories")})
}

/// Drops entries for types and categories no longer registered.
pub(crate) fn clean_map(map: Option<&Value>, types: &TypeRegistry) -> ChannelMap {
    let mut map = normalise_map(map);
    if let Some(entries) = map.get_mut("types") {
        entries.retain(|key, _| types.has(key));
    }
    if let Some(entries) = map.get_mut("categories") {
        entries.retain(|key, _| types.has_category(key));
    }
    map
}

/// Whether `channel` of `kind` can't be switched off.
#[must_use]
pub fn locked(kind: &dyn NotificationType, channel: Channel, config: &NotificationsConfig) -> bool {
    kind.mandatory() || (channel == Channel::Inbox && !config.inbox_mutable)
}

/// Whether the user may switch `channel` of `kind` off.
#[must_use]
pub fn switchable(kind: &dyn NotificationType, channel: Channel, config: &NotificationsConfig) -> bool {
    kind.channels().contains(&channel) && !locked(kind, channel, config)
}

/// Whether a category's `channel` can't be switched off.
#[must_use]
pub fn category_locked(channel: Channel, config: &NotificationsConfig) -> bool {
    channel == Channel::Inbox && !config.inbox_mutable
}

/// Whether `channel` of `kind` is on for the owner of `map`.
#[must_use]
pub fn enabled_in(
    kind: &dyn NotificationType,
    channel: Channel,
    map: &ChannelMap,
    config: &NotificationsConfig,
) -> bool {
    if !kind.channels().contains(&channel) {
        return false;
    }
    if locked(kind, channel, config) {
        return true;
    }
    let lookup = |scope: &str, key: &str| {
        map.get(scope)
            .and_then(|entries| entries.get(key))
            .and_then(|channels| channels.get(channel.as_str()))
            .copied()
    };
    lookup("types", kind.key())
        .or_else(|| lookup("categories", &kind.category()))
        .unwrap_or_else(|| kind.enabled_by_default(channel))
}

/// Whether `channel` of `kind` is on for `user`.
pub async fn enabled(
    kind: &dyn NotificationType,
    channel: Channel,
    user: &ModelRef,
    config: &NotificationsConfig,
) -> Result<bool> {
    if !kind.channels().contains(&channel) {
        return Ok(false);
    }
    if locked(kind, channel, config) {
        return Ok(true);
    }
    Ok(enabled_in(kind, channel, &channel_map(user).await?, config))
}

/// The digest preference of `user`.
pub async fn digest(user: &ModelRef, config: &NotificationsConfig) -> Result<DigestPreferenceData> {
    if let Some(Value::Object(stored)) = read::<DigestPreference>(user).await?
        && let Some(frequency) = stored
            .get("frequency")
            .and_then(Value::as_str)
            .and_then(DigestFrequency::from_value)
    {
        let time = stored
            .get("time")
            .and_then(Value::as_str)
            .filter(|time| is_time(time))
            .map(str::to_owned);
        return Ok(DigestPreferenceData { frequency, time });
    }
    Ok(DigestPreferenceData {
        frequency: config.digest_default,
        time: None,
    })
}

/// The stored quiet hours of `user`.
pub async fn stored_quiet_hours(user: &ModelRef) -> Result<Option<QuietHours>> {
    Ok(match read::<QuietHoursPreference>(user).await? {
        Some(Value::Object(stored)) => match (
            stored.get("start").and_then(Value::as_str),
            stored.get("end").and_then(Value::as_str),
        ) {
            (Some(start), Some(end)) => QuietHours::new(start, end),
            _ => None,
        },
        _ => None,
    })
}

/// The quiet hours in force for `user` (stored, else the default; none when switched off).
pub async fn quiet_hours(user: &ModelRef, config: &NotificationsConfig) -> Result<Option<QuietHours>> {
    if !config.quiet_hours_enabled {
        return Ok(None);
    }
    Ok(stored_quiet_hours(user).await?.or_else(|| config.default_quiet_hours()))
}

/// The stored timezone of `user`.
pub async fn stored_timezone(user: &ModelRef) -> Result<Option<String>> {
    Ok(read::<TimezonePreference>(user)
        .await?
        .filter(|timezone| !timezone.is_empty()))
}

/// Runs `work` holding the user's preferences lock and in one transaction (PHP
/// `Preferences::atomically`); another writer holding it for longer than
/// `min(lock_seconds, 5)` seconds fails with [`NotificationsError::PreferencesLocked`].
///
/// Like PHP, the lock is released once the surrounding transaction commits (at once outside
/// one), so a host transaction keeps it until its own commit, and a second write of the same user
/// in that transaction re-enters it. A failed write releases it at once. A host transaction that
/// rolls back after a successful write leaves it to expire after `lock_seconds`: Laravel Rust has
/// no after-rollback hook.
pub(crate) async fn atomically<T, F, Fut>(user: &ModelRef, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send,
    Fut: Future<Output = Result<T>> + Send,
{
    let config = NotificationsConfig::current();
    let seconds = config.lock_seconds.get();
    let name = format!("notifications:prefs:{}", keys::digest(&identity(user)));
    let store = config.lock_store.trim().to_owned();
    let repository = if store.is_empty() {
        None
    } else {
        Some(laravel::cache::store(&store)?)
    };
    let held = format!("notifications.preferences_lock.{name}");
    // Re-entered: this task's context already holds the lock (a second write in one transaction).
    if let Some(owner) = laravel::context::get_hidden::<String>(&held) {
        let restored = match &repository {
            Some(repository) => repository.restore_lock(&name, &owner),
            None => laravel::cache::restore_lock(&name, &owner)?,
        };
        if restored.is_owned().await? {
            return transaction(work).await;
        }
    }
    let lock = match &repository {
        Some(repository) => repository.lock(&name, seconds.seconds()),
        None => laravel::cache::lock(&name, seconds.seconds())?,
    };
    let wait = std::time::Duration::from_secs(u64::try_from(seconds.min(5)).unwrap_or(5));
    let started = std::time::Instant::now();
    while !lock.acquire().await? {
        if started.elapsed() >= wait {
            return Err(NotificationsError::PreferencesLocked);
        }
        laravel::task::sleep(250.milliseconds()).await;
    }
    let owner = lock.owner().to_owned();
    laravel::context::add_hidden(&held, &owner);
    let outcome = transaction(work).await;
    let release = move || async move {
        if laravel::context::Context::current().is_some() {
            laravel::context::forget_hidden(&held);
        }
        let lock = if store.is_empty() {
            laravel::cache::restore_lock(&name, &owner)?
        } else {
            laravel::cache::store(&store)?.restore_lock(&name, &owner)
        };
        lock.release().await?;
        Ok(())
    };
    if outcome.is_err() {
        release().await?;
        return outcome;
    }
    // Released when the host's transaction commits (now, outside one).
    laravel::db::after_commit(release).await?;
    outcome
}

async fn transaction<T, F, Fut>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send,
    Fut: Future<Output = Result<T>> + Send,
{
    laravel::db::transaction(async move |_| work().await.map_err(NotificationsError::into_framework))
        .await
        .map_err(NotificationsError::from)
}

/// Writes `O` for `user`: `None` forgets it.
pub(crate) async fn store<O: Setting>(user: &ModelRef, value: Option<O::Value>) -> Result<()> {
    let context = O::scoped(Some(user.clone()));
    without_authorization(async move {
        match value {
            Some(value) => context.set(value).await,
            None => context.forget().await,
        }
    })
    .await?;
    Ok(())
}

/// The raw stored value of `O` for `user`.
pub(crate) async fn raw<O: Setting>(user: &ModelRef) -> Result<Option<O::Value>> {
    read::<O>(user).await
}

fn channels_json(channels: &BTreeMap<String, bool>) -> Value {
    if channels.is_empty() {
        json!([])
    } else {
        Value::Object(
            channels
                .iter()
                .map(|(channel, on)| (channel.clone(), Value::Bool(*on)))
                .collect(),
        )
    }
}

fn keyed(key: &str, channels: &BTreeMap<String, bool>) -> Value {
    let mut object = Map::new();
    object.insert(key.to_owned(), channels_json(channels));
    Value::Object(object)
}

async fn changed(user: &ModelRef, scope: &str, old: Value, new: Value) -> Result<()> {
    crate::events::NotificationPreferenceChanged {
        user: user.clone(),
        scope: scope.to_owned(),
        old,
        new,
    }
    .dispatch()
    .await?;
    Ok(())
}

async fn write_map(user: &ModelRef, map: &ChannelMap) -> Result<()> {
    let empty = map.values().all(BTreeMap::is_empty);
    store::<ChannelPreferences>(user, if empty { None } else { Some(stored_map(map)) }).await
}

/// Sets (or, with `None`, resets) `channels` of type `kind` for `user`, under the lock.
pub(crate) async fn set_channel_locked(
    user: &ModelRef,
    kind: &dyn NotificationType,
    channels: &[Channel],
    enabled: Option<bool>,
    types: &TypeRegistry,
) -> Result<()> {
    let config = NotificationsConfig::current();
    let key = kind.key().to_owned();
    if enabled == Some(false) && kind.mandatory() {
        return Err(NotificationsError::MandatoryNotification { kind: key });
    }
    if enabled == Some(false) && channels.is_empty() {
        return Err(NotificationsError::NothingToMute { kind: key });
    }
    if enabled == Some(false)
        && let Some(channel) = channels.iter().find(|channel| !switchable(kind, **channel, &config))
    {
        return Err(NotificationsError::ChannelLocked {
            kind: key,
            channel: channel.as_str().to_owned(),
        });
    }
    let channels: Vec<Channel> = if enabled == Some(true) {
        channels
            .iter()
            .copied()
            .filter(|channel| switchable(kind, *channel, &config))
            .collect()
    } else {
        channels.to_vec()
    };
    if enabled == Some(true) && channels.is_empty() {
        return Ok(());
    }
    let mut map = clean_map(raw::<ChannelPreferences>(user).await?.as_ref(), types);
    let entries = map.entry("types".to_owned()).or_default();
    let old = entries.get(&key).cloned().unwrap_or_default();
    let entry = entries.entry(key.clone()).or_default();
    for channel in &channels {
        match enabled {
            None => {
                entry.remove(channel.as_str());
            }
            Some(on) => {
                entry.insert(channel.as_str().to_owned(), on);
            }
        }
    }
    let new = entry.clone();
    if new.is_empty() {
        entries.remove(&key);
    }
    write_map(user, &map).await?;
    if old != new {
        changed(user, "type", keyed(&key, &old), keyed(&key, &new)).await?;
    }
    Ok(())
}

/// Sets `channels` of a category for `user`, under the lock.
pub(crate) async fn set_category_locked(
    user: &ModelRef,
    category: &str,
    channels: &[Channel],
    enabled: Option<bool>,
    types: &TypeRegistry,
) -> Result<()> {
    let config = NotificationsConfig::current();
    if !types.has_category(category) {
        return Err(NotificationsError::UnknownCategory {
            category: category.to_owned(),
        });
    }
    if enabled == Some(false)
        && let Some(channel) = channels.iter().find(|channel| category_locked(**channel, &config))
    {
        return Err(NotificationsError::CategoryChannelLocked {
            category: category.to_owned(),
            channel: channel.as_str().to_owned(),
        });
    }
    let channels: Vec<Channel> = if enabled == Some(true) {
        channels
            .iter()
            .copied()
            .filter(|channel| !category_locked(*channel, &config))
            .collect()
    } else {
        channels.to_vec()
    };
    if enabled == Some(true) && channels.is_empty() {
        return Ok(());
    }
    let mut map = clean_map(raw::<ChannelPreferences>(user).await?.as_ref(), types);
    let entries = map.entry("categories".to_owned()).or_default();
    let old = entries.get(category).cloned().unwrap_or_default();
    let entry = entries.entry(category.to_owned()).or_default();
    for channel in &channels {
        match enabled {
            None => {
                entry.remove(channel.as_str());
            }
            Some(on) => {
                entry.insert(channel.as_str().to_owned(), on);
            }
        }
    }
    let new = entry.clone();
    if new.is_empty() {
        entries.remove(category);
    }
    write_map(user, &map).await?;
    if old != new {
        changed(user, "category", keyed(category, &old), keyed(category, &new)).await?;
    }
    Ok(())
}

/// Clears every channel override of `user`, under the lock.
pub(crate) async fn reset_locked(user: &ModelRef) -> Result<()> {
    let old = normalise_map(raw::<ChannelPreferences>(user).await?.as_ref());
    store::<ChannelPreferences>(user, None).await?;
    if old.values().any(|entries| !entries.is_empty()) {
        changed(user, "reset", stored_map(&old), Value::Null).await?;
    }
    Ok(())
}

/// Sets the digest of `user`, under the lock, and moves its parked mail.
pub(crate) async fn set_digest_locked(user: &Host, preference: &DigestPreferenceData) -> Result<()> {
    if let Some(time) = &preference.time
        && !is_time(time)
    {
        return Err(NotificationsError::InvalidTime { value: time.clone() });
    }
    let reference = user.reference();
    let old = raw::<DigestPreference>(&reference).await?.unwrap_or(Value::Null);
    let mut stored = Map::new();
    stored.insert("frequency".into(), json!(preference.frequency.as_str()));
    if let Some(time) = &preference.time {
        stored.insert("time".into(), json!(time));
    }
    store::<DigestPreference>(&reference, Some(Value::Object(stored))).await?;
    recompute_deferred(user).await?;
    changed(
        &reference,
        "digest",
        old,
        json!({"frequency": preference.frequency.as_str(), "time": preference.time}),
    )
    .await
}

/// Sets (or clears) the quiet hours of `user`, under the lock, and moves its held mail.
pub(crate) async fn set_quiet_hours_locked(user: &Host, quiet: Option<&QuietHours>) -> Result<()> {
    if let Some(quiet) = quiet {
        for time in [&quiet.start, &quiet.end] {
            if !is_time(time) {
                return Err(NotificationsError::InvalidTime { value: time.clone() });
            }
        }
        if quiet.start == quiet.end {
            return Err(NotificationsError::InvalidQuietHours);
        }
    }
    let reference = user.reference();
    let old = raw::<QuietHoursPreference>(&reference).await?.unwrap_or(Value::Null);
    let new = quiet.map(|quiet| json!({"start": quiet.start, "end": quiet.end}));
    store::<QuietHoursPreference>(&reference, new.clone()).await?;
    recompute_deferred(user).await?;
    changed(&reference, "quiet_hours", old, new.unwrap_or(Value::Null)).await
}

/// Sets (or clears) the timezone of `user`, under the lock, and moves its deferred mail.
pub(crate) async fn set_timezone_locked(user: &Host, timezone: Option<&str>) -> Result<()> {
    if let Some(timezone) = timezone
        && !valid_timezone(timezone)
    {
        return Err(NotificationsError::InvalidTimezone {
            value: timezone.to_owned(),
        });
    }
    let reference = user.reference();
    let old = raw::<TimezonePreference>(&reference)
        .await?
        .map_or(Value::Null, Value::String);
    store::<TimezonePreference>(&reference, timezone.map(str::to_owned)).await?;
    recompute_deferred(user).await?;
    changed(
        &reference,
        "timezone",
        old,
        timezone.map_or(Value::Null, |timezone| json!(timezone)),
    )
    .await
}

/// Every problem of an update, by field (PHP `PreferenceUpdates::problems`).
#[must_use]
pub fn problems(
    update: &PreferencesUpdate,
    types: &TypeRegistry,
    config: &NotificationsConfig,
) -> Vec<(String, NotificationsError)> {
    let mut problems: Vec<(String, NotificationsError)> = Vec::new();
    let mut put =
        |field: String, problem: NotificationsError| match problems.iter_mut().find(|(known, _)| *known == field) {
            Some(entry) => entry.1 = problem,
            None => problems.push((field, problem)),
        };
    for (key, channels) in &update.channels {
        let Some(kind) = types.get(key) else {
            let shown = key.rsplit('\\').next().unwrap_or(key).to_owned();
            put(
                format!("channels.{key}"),
                NotificationsError::UnknownType { kind: shown },
            );
            continue;
        };
        for (channel, enabled) in channels {
            match Channel::from_value(channel) {
                None => put(
                    format!("channels.{key}"),
                    NotificationsError::UnknownChannel {
                        channel: channel.clone(),
                    },
                ),
                Some(_) if !enabled && kind.mandatory() => put(
                    format!("channels.{key}.{channel}"),
                    NotificationsError::MandatoryNotification { kind: key.clone() },
                ),
                Some(case) if !enabled && !switchable(kind.as_ref(), case, config) => put(
                    format!("channels.{key}.{channel}"),
                    NotificationsError::ChannelLocked {
                        kind: key.clone(),
                        channel: channel.clone(),
                    },
                ),
                Some(_) => {}
            }
        }
    }
    for (category, channels) in &update.categories {
        if !types.has_category(category) {
            put(
                format!("categories.{category}"),
                NotificationsError::UnknownCategory {
                    category: category.clone(),
                },
            );
            continue;
        }
        for (channel, enabled) in channels {
            match Channel::from_value(channel) {
                None => put(
                    format!("categories.{category}"),
                    NotificationsError::UnknownChannel {
                        channel: channel.clone(),
                    },
                ),
                Some(case) if !enabled && category_locked(case, config) => put(
                    format!("categories.{category}.{channel}"),
                    NotificationsError::CategoryChannelLocked {
                        category: category.clone(),
                        channel: channel.clone(),
                    },
                ),
                Some(_) => {}
            }
        }
    }
    if let Some(time) = update.digest.as_ref().and_then(|digest| digest.time.as_ref())
        && !is_time(time)
    {
        put(
            "digest.time".into(),
            NotificationsError::InvalidTime { value: time.clone() },
        );
    }
    if let Some(Some(quiet)) = &update.quiet_hours {
        for (field, value) in [("start", &quiet.start), ("end", &quiet.end)] {
            if !is_time(value) {
                put(
                    format!("quiet_hours.{field}"),
                    NotificationsError::InvalidTime { value: value.clone() },
                );
            }
        }
        if quiet.start == quiet.end {
            put("quiet_hours".into(), NotificationsError::InvalidQuietHours);
        }
    }
    if let Some(Some(timezone)) = &update.timezone
        && !valid_timezone(timezone)
    {
        put(
            "timezone".into(),
            NotificationsError::InvalidTimezone {
                value: timezone.clone(),
            },
        );
    }
    problems
}

/// Applies an update all at once (PHP `UpdatePreferencesAction`).
pub(crate) async fn update(user: &Host, update: &PreferencesUpdate, types: &TypeRegistry) -> Result<()> {
    let config = NotificationsConfig::current();
    if let Some((_, problem)) = problems(update, types, &config).into_iter().next() {
        return Err(problem);
    }
    let reference = user.reference();
    let (user, update, types) = (std::sync::Arc::clone(user), update.clone(), types.clone());
    Box::pin(atomically(&reference, move || async move {
        let reference = user.reference();
        if !update.channels.is_empty() || !update.categories.is_empty() {
            let mut map = clean_map(raw::<ChannelPreferences>(&reference).await?.as_ref(), &types);
            let mut events = Vec::new();
            for (key, channels) in &update.channels {
                let Some(kind) = types.get(key) else { continue };
                let entries = map.entry("types".to_owned()).or_default();
                let old = entries.get(key).cloned().unwrap_or_default();
                let entry = entries.entry(key.clone()).or_default();
                for (channel, enabled) in channels {
                    if Channel::from_value(channel).is_some_and(|case| switchable(kind.as_ref(), case, &config)) {
                        entry.insert(channel.clone(), *enabled);
                    }
                }
                let new = entry.clone();
                if new.is_empty() {
                    entries.remove(key);
                }
                if old != new {
                    events.push(("type", keyed(key, &old), keyed(key, &new)));
                }
            }
            for (category, channels) in &update.categories {
                let entries = map.entry("categories".to_owned()).or_default();
                let old = entries.get(category).cloned().unwrap_or_default();
                let entry = entries.entry(category.clone()).or_default();
                for (channel, enabled) in channels {
                    if *enabled {
                        entry.remove(channel);
                    } else {
                        entry.insert(channel.clone(), false);
                    }
                }
                let new = entry.clone();
                if new.is_empty() {
                    entries.remove(category);
                }
                if old != new {
                    events.push(("category", keyed(category, &old), keyed(category, &new)));
                }
            }
            write_map(&reference, &map).await?;
            for (scope, old, new) in events {
                changed(&reference, scope, old, new).await?;
            }
        }
        if let Some(digest) = &update.digest {
            set_digest_locked(&user, digest).await?;
        }
        if let Some(quiet) = &update.quiet_hours {
            set_quiet_hours_locked(&user, quiet.as_ref()).await?;
        }
        if let Some(timezone) = &update.timezone {
            set_timezone_locked(&user, timezone.as_deref()).await?;
        }
        Ok(())
    }))
    .await
}

/// Moves `user`'s held and parked mail after a preference change (PHP
/// `RecomputeDeferredDeliveriesAction`).
pub(crate) async fn recompute_deferred(user: &Host) -> Result<()> {
    use crate::models::NotificationDelivery;
    let config = NotificationsConfig::current();
    let reference = user.reference();
    let Some(id) = crate::key_types::user_key(&reference.id) else {
        return Ok(());
    };
    let now = crate::now();
    let zone = crate::time::zone_or_utc(&timezone_of(user).await?);
    let quiet = quiet_hours(&reference, &config).await?;
    let types = TypeRegistry::current().await;
    let rows = |status| {
        NotificationDelivery::query()
            .filter(NotificationDelivery::recipient_type.eq(reference.kind.clone()))
            .filter(NotificationDelivery::recipient_id.eq(id))
            .filter(NotificationDelivery::status.eq(status))
    };
    for delivery in rows(crate::enums::DeliveryStatus::Held).lock_for_update().get().await? {
        let earliest = match types.get(&delivery.kind) {
            Some(kind)
                if delivery.source == crate::sending::SOURCE_TYPE
                    && crate::types::strategy_of(kind.as_ref(), &config) == crate::enums::MailStrategy::Trailing
                    && delivery.window_ends_at.is_some_and(|ends| ends > now) =>
            {
                delivery.window_ends_at.unwrap_or(now)
            }
            _ => now,
        };
        let send_after = QuietHours::after(quiet.as_ref(), earliest, &zone);
        NotificationDelivery::query()
            .filter(NotificationDelivery::id.eq(delivery.id))
            .update()
            .send_after(Some(send_after))
            .await?;
    }
    let digest = digest(&reference, &config).await?;
    let parked = rows(crate::enums::DeliveryStatus::Digest)
        .filter(NotificationDelivery::digest_run_id.is_null())
        .lock_for_update()
        .get()
        .await?;
    for delivery in parked {
        let update = NotificationDelivery::query()
            .filter(NotificationDelivery::id.eq(delivery.id))
            .update();
        if digest.frequency == DigestFrequency::Off {
            update
                .digest_frequency(Some(delivery.digest_frequency.unwrap_or(DigestFrequency::Daily)))
                .digest_period(Some(crate::time::flush_period(now)))
                .send_after(Some(now))
                .await?;
            continue;
        }
        let (due, period) = crate::sending::digest_slot(
            now,
            &zone,
            digest.frequency,
            digest.time.as_deref(),
            quiet.as_ref(),
            &config,
        );
        update
            .digest_frequency(Some(digest.frequency))
            .digest_period(Some(period))
            .send_after(Some(due))
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::valid_timezone;

    /// PHP's `in_array($zone, listIdentifiers(ALL_WITH_BC), true)`: links pass, other spellings and
    /// names only the host's tz database holds don't.
    #[test]
    fn timezones_follow_phps_all_with_bc_list() {
        for name in ["UTC", "Europe/Bratislava", "US/Eastern", "Europe/Kiev", "GMT"] {
            assert!(valid_timezone(name), "{name}");
        }
        for name in ["europe/london", "us/eastern", "posixrules", "+01:00", ""] {
            assert!(!valid_timezone(name), "{name:?}");
        }
    }
}
