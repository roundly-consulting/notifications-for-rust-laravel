//! Handles: one recipient's inbox, one user's preferences, one subject's notifications. Reads go
//! to the database; writes go through the API in the container, so a fake records them.

use std::sync::Arc;

use laravel::pagination::Paginator;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::config::NotificationsConfig;
use crate::contract::NotificationsApi;
use crate::data::{SendNotification, SendResult};
use crate::enums::{CancelReason, Channel, DigestFrequency, ReminderStatus};
use crate::error::Result;
use crate::host::{Context, require};
use crate::inbox::{self, InboxCounts, InboxCursorPage, InboxFilter, InboxStatus};
use crate::models::{InboxItem, NotificationReminder};
use crate::preferences::{
    self, ChannelPreference, DigestPreferenceData, PreferenceRow, PreferencesOverview, PreferencesUpdate,
};
use crate::recipients::Recipients;
use crate::reminders::ReminderRule;
use crate::time::QuietHours;
use crate::types::{TypeDefinition, TypeRegistry};

async fn api() -> Result<Arc<dyn NotificationsApi>> {
    Ok(Arc::from(crate::notifications().await?))
}

/// One recipient's inbox (PHP `InboxHandle`): filters chain, reads query, writes go through the API.
#[derive(Clone, Debug)]
#[must_use]
pub struct InboxHandle {
    recipient: ModelRef,
    filter: InboxFilter,
}

impl InboxHandle {
    /// The inbox of `recipient`.
    pub fn new(recipient: ModelRef) -> Self {
        Self {
            recipient,
            filter: InboxFilter::default(),
        }
    }

    /// The recipient.
    #[must_use]
    pub fn recipient(&self) -> &ModelRef {
        &self.recipient
    }

    /// The current filter.
    #[must_use]
    pub fn filter(&self) -> &InboxFilter {
        &self.filter
    }

    fn with_status(mut self, status: InboxStatus) -> Self {
        self.filter.status = status;
        self
    }

    /// Unread items only.
    pub fn unread(self) -> Self {
        self.with_status(InboxStatus::Unread)
    }

    /// Read items only.
    pub fn read(self) -> Self {
        self.with_status(InboxStatus::Read)
    }

    /// Archived items only.
    pub fn archived(self) -> Self {
        self.with_status(InboxStatus::Archived)
    }

    /// Archived items too.
    pub fn with_archived(self) -> Self {
        self.with_status(InboxStatus::All)
    }

    /// Items in `context` (a key, or a model).
    pub fn in_context(mut self, context: impl Into<Context>) -> Self {
        self.filter.context = Some(InboxFilter::context_key(&context.into()));
        self.filter.without_context = false;
        self
    }

    /// Items without a context.
    pub fn without_context(mut self) -> Self {
        self.filter.context = None;
        self.filter.without_context = true;
        self
    }

    /// Items in any context.
    pub fn all_contexts(mut self) -> Self {
        self.filter.context = None;
        self.filter.without_context = false;
        self
    }

    /// Items of a category.
    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.filter.category = Some(category.into());
        self
    }

    /// Items of a type.
    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.filter.kind = Some(kind.into());
        self
    }

    /// Items with an event since `since`.
    pub fn since(mut self, since: Timestamp) -> Self {
        self.filter.since = Some(since);
        self
    }

    /// A page, newest first (`per_page` clamped to the configured maximum).
    ///
    /// # Errors
    ///
    /// Fails for an unregistered recipient, or on a database error.
    pub async fn paginate(&self, per_page: Option<i64>, page: Option<u64>) -> Result<Paginator<InboxItem>> {
        inbox::paginate(
            &require(&self.recipient).await?,
            &self.filter,
            inbox::per_page(per_page),
            page,
        )
        .await
    }

    /// A cursor page, newest first (`per_page` clamped like [`Self::paginate`]): `cursor` is a
    /// page's `next_cursor` or `previous_cursor`, `None` the newest page. Cheaper than
    /// [`Self::paginate`] on a long inbox: no count and no offset.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered recipient, or on a database error.
    pub async fn cursor_paginate(&self, per_page: Option<i64>, cursor: Option<&str>) -> Result<InboxCursorPage> {
        inbox::cursor_paginate(
            &require(&self.recipient).await?,
            &self.filter,
            inbox::per_page(per_page),
            cursor.map(str::to_owned),
        )
        .await
    }

    /// Up to `limit` items (the configured maximum by default), newest first.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered recipient, or on a database error.
    pub async fn get(&self, limit: Option<u64>) -> Result<Vec<InboxItem>> {
        inbox::get(&require(&self.recipient).await?, &self.filter, limit).await
    }

    /// The newest item.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered recipient, or on a database error.
    pub async fn first(&self) -> Result<Option<InboxItem>> {
        Ok(self.get(Some(1)).await?.into_iter().next())
    }

    /// One item, or [`crate::NotificationsError::InboxItemNotFound`].
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's (or no longer visible).
    pub async fn find(&self, item: crate::NotificationId) -> Result<InboxItem> {
        inbox::find_visible(&require(&self.recipient).await?, item).await
    }

    /// The unread count under the filter's context, category, type and since.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn unread_count(&self) -> Result<i64> {
        inbox::unread_count(&self.recipient, &self.filter).await
    }

    /// The counts: unread, total, and unread per context.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn counts(&self) -> Result<InboxCounts> {
        inbox::counts(&self.recipient).await
    }

    /// Marks one item read.
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's.
    pub async fn mark_read(&self, item: crate::NotificationId) -> Result<&Self> {
        api().await?.mark_read(&self.recipient, item).await?;
        Ok(self)
    }

    /// Marks one item unread.
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's.
    pub async fn mark_unread(&self, item: crate::NotificationId) -> Result<&Self> {
        api().await?.mark_unread(&self.recipient, item).await?;
        Ok(self)
    }

    /// Marks every unread item under the filter read; the count.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn mark_all_read(&self) -> Result<u64> {
        api().await?.mark_all_read(&self.recipient, &self.filter).await
    }

    /// Archives one item.
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's.
    pub async fn archive(&self, item: crate::NotificationId) -> Result<&Self> {
        api().await?.archive(&self.recipient, item).await?;
        Ok(self)
    }

    /// Unarchives one item.
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's.
    pub async fn unarchive(&self, item: crate::NotificationId) -> Result<&Self> {
        api().await?.unarchive(&self.recipient, item).await?;
        Ok(self)
    }

    /// Deletes one item.
    ///
    /// # Errors
    ///
    /// Fails when the item is not the recipient's.
    pub async fn delete(&self, item: crate::NotificationId) -> Result<&Self> {
        api().await?.delete(&self.recipient, item).await?;
        Ok(self)
    }
}

/// One user's preferences (PHP `PreferencesHandle`).
#[derive(Clone, Debug)]
#[must_use]
pub struct PreferencesHandle {
    user: ModelRef,
}

impl PreferencesHandle {
    /// The preferences of `user`.
    pub fn new(user: ModelRef) -> Self {
        Self { user }
    }

    /// The user.
    #[must_use]
    pub fn user(&self) -> &ModelRef {
        &self.user
    }

    fn default_mute_channels() -> Vec<Channel> {
        if NotificationsConfig::current().inbox_mutable {
            vec![Channel::Inbox, Channel::Mail]
        } else {
            vec![Channel::Mail]
        }
    }

    /// Mutes a type (`channel`, or every switchable channel).
    ///
    /// # Errors
    ///
    /// Fails for an unknown, mandatory or locked type.
    pub async fn mute(&self, kind: &str, channel: Option<Channel>) -> Result<&Self> {
        let channels = if let Some(channel) = channel {
            vec![channel]
        } else {
            let config = NotificationsConfig::current();
            let definition = TypeRegistry::current().await.find(kind)?;
            Self::default_mute_channels()
                .into_iter()
                .filter(|candidate| {
                    if definition.mandatory() {
                        definition.channels().contains(candidate)
                    } else {
                        preferences::switchable(definition.as_ref(), *candidate, &config)
                    }
                })
                .collect()
        };
        api()
            .await?
            .set_preference(&self.user, kind, &channels, Some(false))
            .await?;
        Ok(self)
    }

    /// Returns a type (`channel`, or all) to its defaults.
    ///
    /// # Errors
    ///
    /// Fails for an unknown type.
    pub async fn unmute(&self, kind: &str, channel: Option<Channel>) -> Result<&Self> {
        let channels = channel.map_or_else(|| Channel::ALL.to_vec(), |channel| vec![channel]);
        api().await?.set_preference(&self.user, kind, &channels, None).await?;
        Ok(self)
    }

    /// Switches one channel of a type on or off.
    ///
    /// # Errors
    ///
    /// Fails for an unknown, mandatory or locked type.
    pub async fn set(&self, kind: &str, channel: Channel, enabled: bool) -> Result<&Self> {
        api()
            .await?
            .set_preference(&self.user, kind, &[channel], Some(enabled))
            .await?;
        Ok(self)
    }

    /// Mutes a category (`channel`, or the default channels).
    ///
    /// # Errors
    ///
    /// Fails for an unknown category or a locked channel.
    pub async fn mute_category(&self, category: &str, channel: Option<Channel>) -> Result<&Self> {
        let channels = channel.map_or_else(Self::default_mute_channels, |channel| vec![channel]);
        api()
            .await?
            .set_category_preference(&self.user, category, &channels, Some(false))
            .await?;
        Ok(self)
    }

    /// Returns a category (`channel`, or all) to its defaults.
    ///
    /// # Errors
    ///
    /// Fails for an unknown category.
    pub async fn unmute_category(&self, category: &str, channel: Option<Channel>) -> Result<&Self> {
        let channels = channel.map_or_else(|| Channel::ALL.to_vec(), |channel| vec![channel]);
        api()
            .await?
            .set_category_preference(&self.user, category, &channels, None)
            .await?;
        Ok(self)
    }

    /// Sets the digest.
    ///
    /// # Errors
    ///
    /// Fails for an invalid time.
    pub async fn digest(&self, frequency: DigestFrequency, time: Option<&str>) -> Result<&Self> {
        let preference = DigestPreferenceData {
            frequency,
            time: time.map(str::to_owned),
        };
        api().await?.set_digest(&self.user, &preference).await?;
        Ok(self)
    }

    /// Sets quiet hours (`None` clears them).
    ///
    /// # Errors
    ///
    /// Fails for invalid or equal times.
    pub async fn quiet_hours(&self, window: Option<(&str, &str)>) -> Result<&Self> {
        let quiet = window.map(|(start, end)| QuietHours {
            start: start.to_owned(),
            end: end.to_owned(),
        });
        api().await?.set_quiet_hours(&self.user, quiet.as_ref()).await?;
        Ok(self)
    }

    /// Sets the timezone (`None` clears it).
    ///
    /// # Errors
    ///
    /// Fails for an unknown timezone.
    pub async fn timezone(&self, timezone: Option<&str>) -> Result<&Self> {
        api().await?.set_timezone(&self.user, timezone).await?;
        Ok(self)
    }

    /// Applies several changes at once.
    ///
    /// # Errors
    ///
    /// Fails with the first problem; nothing is written then.
    pub async fn update(&self, update: &PreferencesUpdate) -> Result<&Self> {
        api().await?.update_preferences(&self.user, update).await?;
        Ok(self)
    }

    /// Clears every channel override.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn reset(&self) -> Result<&Self> {
        api().await?.reset_preferences(&self.user).await?;
        Ok(self)
    }

    /// Every type with its channels for this user.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn matrix(&self) -> Result<Vec<PreferenceRow>> {
        let config = NotificationsConfig::current();
        let map = preferences::channel_map(&self.user).await?;
        Ok(TypeRegistry::current()
            .await
            .all()
            .iter()
            .map(|kind| PreferenceRow {
                kind: TypeDefinition::of(kind.as_ref()),
                channels: kind
                    .channels()
                    .into_iter()
                    .map(|channel| ChannelPreference {
                        channel,
                        enabled: preferences::enabled_in(kind.as_ref(), channel, &map, &config),
                        default: kind.enabled_by_default(channel),
                        locked: preferences::locked(kind.as_ref(), channel, &config),
                    })
                    .collect(),
            })
            .collect())
    }

    /// Whether `channel` of `kind` is on.
    ///
    /// # Errors
    ///
    /// Fails for an unknown type.
    pub async fn enabled(&self, kind: &str, channel: Channel) -> Result<bool> {
        let definition = TypeRegistry::current().await.find(kind)?;
        preferences::enabled(
            definition.as_ref(),
            channel,
            &self.user,
            &NotificationsConfig::current(),
        )
        .await
    }

    /// Whether the type's mail is off.
    ///
    /// # Errors
    ///
    /// Fails for an unknown type.
    pub async fn muted(&self, kind: &str) -> Result<bool> {
        let definition = TypeRegistry::current().await.find(kind)?;
        Ok(definition.channels().contains(&Channel::Mail)
            && !preferences::enabled(
                definition.as_ref(),
                Channel::Mail,
                &self.user,
                &NotificationsConfig::current(),
            )
            .await?)
    }

    /// The whole settings screen.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered user, or on a database error.
    pub async fn overview(&self) -> Result<PreferencesOverview> {
        Ok(PreferencesOverview {
            rows: self.matrix().await?,
            digest: self.digest_preference().await?,
            quiet_hours: self.quiet_hours_preference().await?,
            timezone: self.resolved_timezone().await?,
        })
    }

    /// The digest preference.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn digest_preference(&self) -> Result<DigestPreferenceData> {
        preferences::digest(&self.user, &NotificationsConfig::current()).await
    }

    /// The quiet hours in force.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn quiet_hours_preference(&self) -> Result<Option<QuietHours>> {
        preferences::quiet_hours(&self.user, &NotificationsConfig::current()).await
    }

    /// The resolved timezone.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered user, or on a database error.
    pub async fn resolved_timezone(&self) -> Result<String> {
        preferences::timezone_of(&require(&self.user).await?).await
    }
}

/// One subject's notifications and reminders (PHP `SubjectHandle` + `SubjectReminders`).
#[derive(Clone, Debug)]
#[must_use]
pub struct ForSubject {
    subject: ModelRef,
}

impl ForSubject {
    /// The handle of `subject`.
    pub fn new(subject: ModelRef) -> Self {
        Self { subject }
    }

    /// The subject.
    #[must_use]
    pub fn subject(&self) -> &ModelRef {
        &self.subject
    }

    /// A send of `kind` about this subject.
    pub fn notification(&self, kind: &str, to: impl Into<Recipients>) -> SendNotification {
        SendNotification::new(kind, to).about(self.subject.clone())
    }

    /// Sends `kind` about this subject to `to` with `data`.
    ///
    /// # Errors
    ///
    /// Fails as [`crate::NotificationsApi::send`] does.
    pub async fn send(&self, kind: &str, to: impl Into<Recipients>, data: Map<String, Value>) -> Result<SendResult> {
        api().await?.send(self.notification(kind, to).data(data)).await
    }

    /// Schedules an ad-hoc reminder.
    ///
    /// # Errors
    ///
    /// Fails for an invalid rule or recipients.
    pub async fn remind(
        &self,
        kind: &str,
        rule: &ReminderRule,
        to: impl Into<Recipients>,
        data: &Map<String, Value>,
    ) -> Result<Vec<NotificationReminder>> {
        api().await?.remind(&self.subject, kind, rule, &to.into(), data).await
    }

    /// Schedules the type's reminder rules to `to`.
    ///
    /// # Errors
    ///
    /// Fails for a type about another subject, or unstorable recipients.
    pub async fn schedule(
        &self,
        kind: &str,
        to: impl Into<Recipients>,
        restart: bool,
    ) -> Result<Vec<NotificationReminder>> {
        api()
            .await?
            .schedule_reminders(&self.subject, kind, &to.into(), restart)
            .await
    }

    /// Re-syncs the reminders (after an anchor changed); the count changed.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn sync(&self, kind: Option<&str>) -> Result<u64> {
        api().await?.sync_reminders(&self.subject, kind).await
    }

    /// Cancels pending reminders (of a type, for one recipient); the count.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn cancel(&self, kind: Option<&str>, recipient: Option<&ModelRef>) -> Result<u64> {
        api()
            .await?
            .cancel_reminders(&self.subject, kind, CancelReason::Cancelled, recipient)
            .await
    }

    /// Snoozes a recipient's repeating reminders until `until`.
    ///
    /// # Errors
    ///
    /// Fails for a time not in the future, or a type without a repeating rule.
    pub async fn snooze(&self, kind: &str, recipient: &ModelRef, until: Timestamp) -> Result<u64> {
        api()
            .await?
            .snooze_reminders(&self.subject, kind, recipient, until)
            .await
    }

    /// Acknowledges the reminders (of a type, by one recipient); the count cancelled.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn acknowledge(&self, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64> {
        api().await?.acknowledge(&self.subject, kind, by).await
    }

    /// Removes the notifications (for one recipient); the count.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn revoke(&self, recipient: Option<&ModelRef>) -> Result<u64> {
        api().await?.revoke(&self.subject, recipient).await
    }

    /// The pending reminders (of a type).
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn pending(&self, kind: Option<&str>) -> Result<Vec<NotificationReminder>> {
        Ok(crate::remind::for_subject(&self.subject, kind)
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .order_by(NotificationReminder::due_at)
            .order_by(NotificationReminder::id)
            .get()
            .await?)
    }

    /// Every reminder row (of a type).
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn reminders(&self, kind: Option<&str>) -> Result<Vec<NotificationReminder>> {
        Ok(crate::remind::for_subject(&self.subject, kind)
            .order_by(NotificationReminder::due_at)
            .order_by(NotificationReminder::id)
            .get()
            .await?)
    }
}

/// The handle of a recipient's inbox.
pub fn inbox(recipient: ModelRef) -> InboxHandle {
    InboxHandle::new(recipient)
}

/// The handle of a user's preferences.
pub fn preferences(user: ModelRef) -> PreferencesHandle {
    PreferencesHandle::new(user)
}

/// The handle of a subject.
pub fn about(subject: ModelRef) -> ForSubject {
    ForSubject::new(subject)
}

/// The unsubscribe url for `recipient` and `kind` (when links are on and the mail is switchable).
pub async fn unsubscribe_url(recipient: &ModelRef, kind: &str) -> Option<String> {
    let definition = TypeRegistry::current().await.get(kind)?;
    crate::mail::unsubscribe_url(recipient, definition.as_ref(), &NotificationsConfig::current())
}
