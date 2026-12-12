//! The facade surface: every operation with a side effect, so [`crate::NotificationsFake`] can
//! record it. Reads (inbox listings, counts, preference overviews) live on the handles.

use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::data::{InboxMessage, PruneReport, SendNotification, SendResult, SweepReport};
use crate::enums::{CancelReason, Channel, ReminderKind};
use crate::error::Result;
use crate::inbox::InboxFilter;
use crate::mail::UnsubscribeResult;
use crate::models::{InboxItem, NotificationReminder};
use crate::preferences::{DigestPreferenceData, PreferencesUpdate};
use crate::recipients::Recipients;
use crate::reminders::ReminderRule;
use crate::time::QuietHours;

/// The package's API, as registered in the container (the manager, or a fake in tests).
#[async_trait]
pub trait NotificationsApi: Send + Sync + 'static {
    /// Sends a notification.
    async fn send(&self, input: SendNotification) -> Result<SendResult>;

    /// Writes an inbox entry of a type to one recipient (`None`: no access or inbox muted).
    async fn inbox_message(&self, recipient: &ModelRef, message: InboxMessage) -> Result<Option<InboxItem>>;

    /// Marks one item read.
    async fn mark_read(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()>;

    /// Marks one item unread.
    async fn mark_unread(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()>;

    /// Marks every matching item read; the count.
    async fn mark_all_read(&self, recipient: &ModelRef, filter: &InboxFilter) -> Result<u64>;

    /// Archives one item.
    async fn archive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()>;

    /// Unarchives one item.
    async fn unarchive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()>;

    /// Deletes one item.
    async fn delete(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()>;

    /// Removes a subject's notifications (for one recipient); the count.
    async fn revoke(&self, subject: &ModelRef, recipient: Option<&ModelRef>) -> Result<u64>;

    /// A subject was deleted: cancels its reminders and archives or deletes its items per
    /// `NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED`; the count of items.
    async fn subject_deleted(&self, subject: &ModelRef) -> Result<u64>;

    /// Switches channels of a type on, off, or back to the default.
    async fn set_preference(
        &self,
        user: &ModelRef,
        kind: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()>;

    /// Switches channels of a category on, off, or back to the default.
    async fn set_category_preference(
        &self,
        user: &ModelRef,
        category: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()>;

    /// Clears every channel override.
    async fn reset_preferences(&self, user: &ModelRef) -> Result<()>;

    /// Sets the digest.
    async fn set_digest(&self, user: &ModelRef, preference: &DigestPreferenceData) -> Result<()>;

    /// Sets (or clears) quiet hours.
    async fn set_quiet_hours(&self, user: &ModelRef, quiet: Option<&QuietHours>) -> Result<()>;

    /// Sets (or clears) the timezone.
    async fn set_timezone(&self, user: &ModelRef, timezone: Option<&str>) -> Result<()>;

    /// Applies several preference changes at once.
    async fn update_preferences(&self, user: &ModelRef, update: &PreferencesUpdate) -> Result<()>;

    /// Redeems a one-click unsubscribe token.
    async fn unsubscribe(&self, token: &str) -> Result<UnsubscribeResult>;

    /// Re-syncs a subject's reminders; the count changed.
    async fn sync_reminders(&self, subject: &ModelRef, kind: Option<&str>) -> Result<u64>;

    /// Schedules a type's reminders for a subject.
    async fn schedule_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        to: &Recipients,
        restart: bool,
    ) -> Result<Vec<NotificationReminder>>;

    /// Schedules an ad-hoc reminder.
    async fn remind(
        &self,
        subject: &ModelRef,
        kind: &str,
        rule: &ReminderRule,
        to: &Recipients,
        data: &Map<String, Value>,
    ) -> Result<Vec<NotificationReminder>>;

    /// Cancels a subject's pending reminders; the count.
    async fn cancel_reminders(
        &self,
        subject: &ModelRef,
        kind: Option<&str>,
        reason: CancelReason,
        recipient: Option<&ModelRef>,
    ) -> Result<u64>;

    /// Snoozes a recipient's repeating chains; the count.
    async fn snooze_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        recipient: &ModelRef,
        until: Timestamp,
    ) -> Result<u64>;

    /// Acknowledges a subject's reminders; the count cancelled.
    async fn acknowledge(&self, subject: &ModelRef, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64>;

    /// Fires due reminders and escalations.
    async fn fire_due_reminders(&self, kind: Option<ReminderKind>) -> Result<(u64, u64)>;

    /// Syncs every subject of a type; the count.
    async fn backfill_reminders(&self, kind: &str) -> Result<u64>;

    /// Starts due digests; the count.
    async fn send_due_digests(&self) -> Result<u64>;

    /// Dispatches due deliveries; the count.
    async fn dispatch_due_deliveries(&self) -> Result<u64>;

    /// Runs the sweep.
    async fn sweep(&self, only: Option<&[String]>) -> Result<SweepReport>;

    /// Prunes old rows.
    async fn prune(&self) -> Result<PruneReport>;
}
