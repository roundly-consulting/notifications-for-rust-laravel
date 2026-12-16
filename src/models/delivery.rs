//! The `notification_deliveries` row: a mail waiting, held, parked for a digest, or sent.

use laravel::db::Builder;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::enums::{CancelReason, Channel, DeliveryStatus, DigestFrequency};

/// One mail to one recipient, and every event folded into it.
#[model(table = "notification_deliveries")]
pub struct NotificationDelivery {
    /// The key.
    pub id: crate::NotificationId,
    /// The recipient's morph name.
    pub recipient_type: String,
    /// The recipient's key.
    pub recipient_id: crate::HostKey,
    /// The type key.
    #[column("type")]
    #[serde(rename = "type")]
    pub kind: String,
    /// The channel (always mail).
    pub channel: Channel,
    /// The subject's morph name.
    pub subject_type: Option<String>,
    /// The subject's key.
    pub subject_id: Option<crate::SubjectKey>,
    /// The inbox item of the same event.
    pub inbox_item_id: Option<crate::NotificationId>,
    /// The digest run it went out with.
    pub digest_run_id: Option<crate::NotificationId>,
    /// The digest it is parked for.
    pub digest_frequency: Option<DigestFrequency>,
    /// The digest period it is parked for.
    pub digest_period: Option<String>,
    /// The state.
    pub status: DeliveryStatus,
    /// The fold key while it is open.
    pub open_key: Option<String>,
    /// When its window ends.
    pub window_ends_at: Option<Timestamp>,
    /// When it may send.
    pub send_after: Option<Timestamp>,
    /// Events folded into it.
    #[default]
    pub events_count: i64,
    /// The first event.
    pub first_event_at: Timestamp,
    /// The latest event.
    pub last_event_at: Timestamp,
    /// The latest actor's morph name.
    pub actor_type: Option<String>,
    /// The latest actor's key.
    pub actor_id: Option<crate::HostKey>,
    /// The context key.
    pub context_key: Option<String>,
    /// The context label.
    pub context_label: Option<String>,
    /// The latest event's data (plus `_notifications` meta).
    pub data: Value,
    /// A serialized payload (PHP interop only; unused here).
    pub payload: Option<String>,
    /// The notification id (PHP interop only).
    pub notification_id: Option<String>,
    /// Where it came from (`type`).
    #[default]
    pub source: String,
    /// Send attempts.
    #[default]
    pub attempts: i64,
    /// When a worker claimed it.
    pub claimed_at: Option<Timestamp>,
    /// When it was sent.
    pub sent_at: Option<Timestamp>,
    /// Why it was cancelled.
    pub cancel_reason: Option<CancelReason>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
}

impl NotificationDelivery {
    /// Live (not deleted) deliveries.
    pub fn live() -> Builder<Self> {
        Self::query().filter(Self::deleted_at.is_null())
    }

    /// The recipient.
    pub fn recipient(&self) -> ModelRef {
        ModelRef::new(self.recipient_type.clone(), self.recipient_id)
    }

    /// The subject, if any.
    pub fn subject(&self) -> Option<ModelRef> {
        Some(ModelRef::new(self.subject_type.clone()?, self.subject_id?))
    }

    /// The latest actor, if any.
    pub fn actor(&self) -> Option<ModelRef> {
        Some(ModelRef::new(self.actor_type.clone()?, self.actor_id?))
    }

    /// The data, as an object.
    pub fn data_map(&self) -> Map<String, Value> {
        super::object(&self.data)
    }
}

/// The factory of [`NotificationDelivery`] rows.
#[factory(NotificationDelivery)]
pub struct NotificationDeliveryFactory;

impl NotificationDeliveryFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<NotificationDelivery> {
        let now = crate::now();
        create!(NotificationDelivery {
            recipient_type: "user",
            recipient_id: crate::key_types::placeholder::<crate::HostKey>(fake),
            kind: "general.notice",
            channel: Channel::Mail,
            status: DeliveryStatus::Pending,
            events_count: 1_i64,
            first_event_at: now,
            last_event_at: now,
            send_after: Some(now),
            data: json!({}),
            source: "type",
        })
    }

    /// For `recipient`.
    #[must_use]
    pub fn for_recipient(self, recipient: &ModelRef) -> Self {
        let (kind, id) = (
            recipient.kind.clone(),
            crate::key_types::user_key(&recipient.id).unwrap_or_else(crate::HostModelKey::unmatched),
        );
        self.state(move |delivery, _| delivery.recipient_type(&kind).recipient_id(id))
    }

    /// Sent now.
    #[must_use]
    pub fn sent(self) -> Self {
        self.state(|delivery, _| delivery.status(DeliveryStatus::Sent).sent_at(Some(crate::now())))
    }
}
