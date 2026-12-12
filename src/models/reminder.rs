//! The `notification_reminders` row: a scheduled reminder, an escalation level, or a repeating
//! chain's next slot.

use laravel::db::Builder;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::enums::{CancelReason, ReminderKind, ReminderStatus};

/// A reminder or escalation waiting to fire (or what became of it).
#[model(table = "notification_reminders")]
pub struct NotificationReminder {
    /// The key.
    pub id: crate::NotificationId,
    /// A reminder or an escalation.
    pub kind: ReminderKind,
    /// The type key.
    #[column("type")]
    #[serde(rename = "type")]
    pub notification_type: String,
    /// The rule key (`expires_at:before`, `scheduled:every`, `manual`, …).
    pub rule: Option<String>,
    /// The subject's morph name.
    pub subject_type: String,
    /// The subject's key.
    pub subject_id: crate::SubjectKey,
    /// The anchor attribute.
    pub anchor: Option<String>,
    /// The signed offset (`-P7D`).
    pub offset: Option<String>,
    /// The anchor's value when scheduled.
    pub anchor_value: Option<Timestamp>,
    /// When it fires.
    pub due_at: Timestamp,
    /// The escalation level (0 for a reminder).
    #[default]
    pub level: i64,
    /// The reminder an escalation belongs to.
    pub parent_id: Option<crate::NotificationId>,
    /// The stored recipient spec.
    pub recipients: Option<Value>,
    /// The data it sends with.
    pub data: Option<Value>,
    /// The state.
    pub status: ReminderStatus,
    /// The active key while pending.
    pub active_key: Option<String>,
    /// When a worker claimed it.
    pub claimed_at: Option<Timestamp>,
    /// When it fired.
    pub fired_at: Option<Timestamp>,
    /// When it was acknowledged.
    pub acknowledged_at: Option<Timestamp>,
    /// Who acknowledged it (morph name).
    pub acknowledger_type: Option<String>,
    /// Who acknowledged it (key).
    pub acknowledger_id: Option<crate::HostKey>,
    /// Why it was cancelled or skipped.
    pub cancel_reason: Option<CancelReason>,
    /// Fire attempts.
    #[default]
    pub attempts: i64,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
    /// The recipient of a repeating chain (morph name).
    pub recipient_type: Option<String>,
    /// The recipient of a repeating chain (key).
    pub recipient_id: Option<crate::HostKey>,
    /// Until when a snoozed chain stays quiet.
    pub snoozed_until: Option<Timestamp>,
}

impl NotificationReminder {
    /// Live (not deleted) rows.
    pub fn live() -> Builder<Self> {
        Self::query().filter(Self::deleted_at.is_null())
    }

    /// The subject.
    pub fn subject(&self) -> ModelRef {
        ModelRef::new(self.subject_type.clone(), self.subject_id)
    }

    /// The chain's recipient, if any.
    pub fn recipient(&self) -> Option<ModelRef> {
        Some(ModelRef::new(self.recipient_type.clone()?, self.recipient_id?))
    }

    /// The data, as an object.
    pub fn data_map(&self) -> Map<String, Value> {
        self.data.as_ref().map_or_default(super::object)
    }
}

/// The factory of [`NotificationReminder`] rows.
#[factory(NotificationReminder)]
pub struct NotificationReminderFactory;

impl NotificationReminderFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<NotificationReminder> {
        create!(NotificationReminder {
            kind: ReminderKind::Reminder,
            notification_type: "general.notice",
            rule: Some("manual"),
            subject_type: "subject",
            subject_id: crate::key_types::placeholder::<crate::SubjectKey>(fake),
            due_at: crate::now(),
            level: 0_i64,
            status: ReminderStatus::Pending,
        })
    }
}
