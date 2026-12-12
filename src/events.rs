//! The package's events, with the PHP twin's names and payloads. Host models travel as
//! [`ModelRef`]s. Listeners run after the surrounding transaction commits and never after a
//! rollback, like the PHP events (`ShouldDispatchAfterCommit`); outside a transaction they run at
//! once.

use laravel::event::Event;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;

use crate::enums::CancelReason;
use crate::models::{DigestRun, InboxItem, NotificationDelivery, NotificationReminder};

/// A digest went out.
#[derive(Debug, Clone, Event)]
pub struct DigestSent {
    /// The run.
    pub run: DigestRun,
    /// How many entries it carried.
    pub count: i64,
}

/// An escalation level fired.
#[derive(Debug, Clone, Event)]
pub struct EscalationFired {
    /// The escalation row.
    pub reminder: NotificationReminder,
}

/// An inbox item was archived.
#[derive(Debug, Clone, Event)]
pub struct InboxItemArchived {
    /// The item.
    pub item: InboxItem,
}

/// An inbox item was created.
#[derive(Debug, Clone, Event)]
pub struct InboxItemCreated {
    /// The item.
    pub item: InboxItem,
}

/// Inbox items were marked read.
#[derive(Debug, Clone, Event)]
pub struct InboxItemsRead {
    /// Whose.
    pub recipient: ModelRef,
    /// Which.
    pub ids: Vec<crate::NotificationId>,
}

/// An inbox item was unarchived.
#[derive(Debug, Clone, Event)]
pub struct InboxItemUnarchived {
    /// The item.
    pub item: InboxItem,
}

/// An event collapsed into an existing inbox item.
#[derive(Debug, Clone, Event)]
pub struct InboxItemUpdated {
    /// The item.
    pub item: InboxItem,
    /// Its count before.
    pub previous_count: i64,
}

/// A mail failed for good.
#[derive(Debug, Clone, Event)]
pub struct NotificationMailFailed {
    /// The delivery.
    pub delivery: NotificationDelivery,
    /// Why.
    pub reason: CancelReason,
}

/// A mail is held for quiet hours.
#[derive(Debug, Clone, Event)]
pub struct NotificationMailHeld {
    /// The delivery.
    pub delivery: NotificationDelivery,
    /// Until when.
    pub until: Timestamp,
}

/// A mail went out.
#[derive(Debug, Clone, Event)]
pub struct NotificationMailSent {
    /// The delivery.
    pub delivery: NotificationDelivery,
}

/// A mail was not sent: an address is on the suppression list.
#[derive(Debug, Clone, Event)]
pub struct NotificationMailSuppressed {
    /// The recipient.
    pub recipient: ModelRef,
    /// The suppressed addresses.
    pub addresses: Vec<String>,
    /// The delivery, for a typed mail.
    pub delivery: Option<NotificationDelivery>,
    /// The run, for a digest.
    pub digest_run: Option<DigestRun>,
}

/// A mail hit the rate limit.
#[derive(Debug, Clone, Event)]
pub struct NotificationMailThrottled {
    /// The delivery.
    pub delivery: NotificationDelivery,
    /// When it may go.
    pub until: Timestamp,
    /// Deferred (`true`) or skipped.
    pub deferred: bool,
}

/// A user changed a preference.
#[derive(Debug, Clone, Event)]
pub struct NotificationPreferenceChanged {
    /// The user.
    pub user: ModelRef,
    /// `type`, `category`, `digest`, `quiet_hours`, `timezone` or `reset`.
    pub scope: String,
    /// The value before.
    pub old: Value,
    /// The value after.
    pub new: Value,
}

/// A recipient was skipped (`no_access`).
#[derive(Debug, Clone, Event)]
pub struct RecipientSkipped {
    /// The type key.
    pub kind: String,
    /// The recipient.
    pub recipient: ModelRef,
    /// Why.
    pub reason: String,
}

/// A reminder was cancelled.
#[derive(Debug, Clone, Event)]
pub struct ReminderCancelled {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder fired.
#[derive(Debug, Clone, Event)]
pub struct ReminderFired {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder moved.
#[derive(Debug, Clone, Event)]
pub struct ReminderRescheduled {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder was scheduled.
#[derive(Debug, Clone, Event)]
pub struct ReminderScheduled {
    /// The reminder.
    pub reminder: NotificationReminder,
}
