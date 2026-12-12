//! The manager: the contract's implementation, one action per method, plus the reads and
//! building blocks hosts and jobs reach directly.

use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::actions;
use crate::config::NotificationsConfig;
use crate::contract::NotificationsApi;
use crate::data::{InboxMessage, PruneReport, SendNotification, SendResult, SweepReport};
use crate::enums::{CancelReason, Channel, ReminderKind};
use crate::error::Result;
use crate::inbox::InboxFilter;
use crate::mail::{NotificationMail, UnsubscribeResult};
use crate::models::{InboxItem, NotificationReminder};
use crate::preferences::{DigestPreferenceData, PreferencesUpdate};
use crate::recipients::Recipients;
use crate::reminders::ReminderRule;
use crate::time::QuietHours;

/// The contract's implementation, for dependency injection.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotificationsManager;

impl NotificationsManager {
    /// The manager.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Sends one claimed digest run (the queued job's work).
    ///
    /// # Errors
    ///
    /// Fails on a database or mail error.
    pub async fn send_digest(&self, run: crate::NotificationId) -> Result<()> {
        actions::SendDigest::new().execute(run).await
    }

    /// The digest `user` would get now.
    ///
    /// # Errors
    ///
    /// Fails for an unregistered user model, or on a database error.
    pub async fn preview_digest(&self, user: &ModelRef) -> Result<Option<NotificationMail>> {
        actions::PreviewDigest::new().execute(user).await
    }

    /// Sends one mail delivery (the queued job's work).
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn deliver_mail(&self, delivery: crate::NotificationId) -> Result<()> {
        actions::DeliverMail::new().execute(delivery).await
    }

    /// Expires stale claims; the count.
    ///
    /// # Errors
    ///
    /// Fails on a database error.
    pub async fn expire_stale_claims(&self) -> Result<u64> {
        actions::ExpireStaleClaims::new().execute().await
    }
}

#[async_trait]
impl NotificationsApi for NotificationsManager {
    async fn send(&self, input: SendNotification) -> Result<SendResult> {
        Box::pin(actions::SendNotification::new().execute(input)).await
    }

    async fn inbox_message(&self, recipient: &ModelRef, message: InboxMessage) -> Result<Option<InboxItem>> {
        Box::pin(actions::RecordInboxMessage::new().execute(recipient, message)).await
    }

    async fn mark_read(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        actions::MarkInboxItemRead::new()
            .execute(recipient, item)
            .await
            .map(|_| ())
    }

    async fn mark_unread(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        actions::MarkInboxItemUnread::new()
            .execute(recipient, item)
            .await
            .map(|_| ())
    }

    async fn mark_all_read(&self, recipient: &ModelRef, filter: &InboxFilter) -> Result<u64> {
        actions::MarkAllInboxItemsRead::new().execute(recipient, filter).await
    }

    async fn archive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        actions::ArchiveInboxItem::new()
            .execute(recipient, item)
            .await
            .map(|_| ())
    }

    async fn unarchive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        actions::UnarchiveInboxItem::new()
            .execute(recipient, item)
            .await
            .map(|_| ())
    }

    async fn delete(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        actions::DeleteInboxItem::new().execute(recipient, item).await
    }

    async fn revoke(&self, subject: &ModelRef, recipient: Option<&ModelRef>) -> Result<u64> {
        actions::RevokeNotifications::new().execute(subject, recipient).await
    }

    async fn subject_deleted(&self, subject: &ModelRef) -> Result<u64> {
        actions::CancelReminders::new()
            .execute(subject, None, CancelReason::SubjectDeleted, None)
            .await?;
        let mode = NotificationsConfig::current().on_subject_deleted;
        if mode == "keep" {
            return Ok(0);
        }
        actions::ForgetSubjectInbox::new().execute(subject, &mode).await
    }

    async fn set_preference(
        &self,
        user: &ModelRef,
        kind: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        Box::pin(actions::SetChannelPreference::new().execute(user, kind, channels, enabled)).await
    }

    async fn set_category_preference(
        &self,
        user: &ModelRef,
        category: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        Box::pin(actions::SetCategoryPreference::new().execute(user, category, channels, enabled)).await
    }

    async fn reset_preferences(&self, user: &ModelRef) -> Result<()> {
        actions::ResetPreferences::new().execute(user).await
    }

    async fn set_digest(&self, user: &ModelRef, preference: &DigestPreferenceData) -> Result<()> {
        Box::pin(actions::SetDigestPreference::new().execute(user, preference)).await
    }

    async fn set_quiet_hours(&self, user: &ModelRef, quiet: Option<&QuietHours>) -> Result<()> {
        Box::pin(actions::SetQuietHours::new().execute(user, quiet)).await
    }

    async fn set_timezone(&self, user: &ModelRef, timezone: Option<&str>) -> Result<()> {
        Box::pin(actions::SetNotificationTimezone::new().execute(user, timezone)).await
    }

    async fn update_preferences(&self, user: &ModelRef, update: &PreferencesUpdate) -> Result<()> {
        Box::pin(actions::UpdatePreferences::new().execute(user, update)).await
    }

    async fn unsubscribe(&self, token: &str) -> Result<UnsubscribeResult> {
        Box::pin(actions::RedeemUnsubscribe::new().execute(token)).await
    }

    async fn sync_reminders(&self, subject: &ModelRef, kind: Option<&str>) -> Result<u64> {
        actions::SyncReminders::new().execute(subject, kind).await
    }

    async fn schedule_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        to: &Recipients,
        restart: bool,
    ) -> Result<Vec<NotificationReminder>> {
        actions::ScheduleReminders::new()
            .execute(subject, kind, to, restart)
            .await
    }

    async fn remind(
        &self,
        subject: &ModelRef,
        kind: &str,
        rule: &ReminderRule,
        to: &Recipients,
        data: &Map<String, Value>,
    ) -> Result<Vec<NotificationReminder>> {
        actions::Remind::new().execute(subject, kind, rule, to, data).await
    }

    async fn cancel_reminders(
        &self,
        subject: &ModelRef,
        kind: Option<&str>,
        reason: CancelReason,
        recipient: Option<&ModelRef>,
    ) -> Result<u64> {
        actions::CancelReminders::new()
            .execute(subject, kind, reason, recipient)
            .await
    }

    async fn snooze_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        recipient: &ModelRef,
        until: Timestamp,
    ) -> Result<u64> {
        actions::SnoozeReminders::new()
            .execute(subject, kind, recipient, until)
            .await
    }

    async fn acknowledge(&self, subject: &ModelRef, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64> {
        actions::Acknowledge::new().execute(subject, kind, by).await
    }

    async fn fire_due_reminders(&self, kind: Option<ReminderKind>) -> Result<(u64, u64)> {
        Box::pin(actions::FireDueReminders::new().execute(kind)).await
    }

    async fn backfill_reminders(&self, kind: &str) -> Result<u64> {
        actions::BackfillReminders::new().execute(kind).await
    }

    async fn send_due_digests(&self) -> Result<u64> {
        actions::SendDueDigests::new().execute().await
    }

    async fn dispatch_due_deliveries(&self) -> Result<u64> {
        actions::DispatchDueDeliveries::new().execute().await
    }

    async fn sweep(&self, only: Option<&[String]>) -> Result<SweepReport> {
        Box::pin(actions::Sweep::new().execute(only)).await
    }

    async fn prune(&self) -> Result<PruneReport> {
        actions::PruneNotifications::new().execute().await
    }
}
