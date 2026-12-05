//! The package's events, with the PHP twin's names and payloads. Host models travel as
//! [`ModelRef`]s. They are dispatched at once, like the PHP events.

use laravel::event::Event;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;

use crate::enums::CancelReason;
use crate::models::{DigestRun, InboxItem, NotificationDelivery, NotificationReminder};

/// A digest went out.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct DigestSent {
    /// The run.
    pub run: DigestRun,
    /// How many entries it carried.
    pub count: i64,
}

/// An escalation level fired.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct EscalationFired {
    /// The escalation row.
    pub reminder: NotificationReminder,
}

/// An inbox item was archived.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct InboxItemArchived {
    /// The item.
    pub item: InboxItem,
}

/// An inbox item was created.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct InboxItemCreated {
    /// The item.
    pub item: InboxItem,
}

/// Inbox items were marked read.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct InboxItemsRead {
    /// Whose.
    pub recipient: ModelRef,
    /// Which.
    pub ids: Vec<i64>,
}

/// An inbox item was unarchived.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct InboxItemUnarchived {
    /// The item.
    pub item: InboxItem,
}

/// An event collapsed into an existing inbox item.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct InboxItemUpdated {
    /// The item.
    pub item: InboxItem,
    /// Its count before.
    pub previous_count: i64,
}

/// A mail failed for good.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct NotificationMailFailed {
    /// The delivery.
    pub delivery: NotificationDelivery,
    /// Why.
    pub reason: CancelReason,
}

/// A mail is held for quiet hours.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct NotificationMailHeld {
    /// The delivery.
    pub delivery: NotificationDelivery,
    /// Until when.
    pub until: Timestamp,
}

/// A mail went out.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct NotificationMailSent {
    /// The delivery.
    pub delivery: NotificationDelivery,
}

/// A mail was not sent: an address is on the suppression list.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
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
#[event(at_dispatch)]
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
#[event(at_dispatch)]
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
#[event(at_dispatch)]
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
#[event(at_dispatch)]
pub struct ReminderCancelled {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder fired.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct ReminderFired {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder moved.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct ReminderRescheduled {
    /// The reminder.
    pub reminder: NotificationReminder,
}

/// A reminder was scheduled.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct ReminderScheduled {
    /// The reminder.
    pub reminder: NotificationReminder,
}
