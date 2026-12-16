//! The `notification_inbox_items` row: one (collapsed) entry in a recipient's inbox.

use laravel::db::Builder;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::enums::Priority;
use crate::host::ContextReference;

/// One entry in a recipient's inbox: a notification, or several that collapsed into it.
#[model(table = "notification_inbox_items")]
pub struct InboxItem {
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
    /// The category.
    pub category: String,
    /// The priority.
    pub priority: Priority,
    /// The subject's morph name.
    pub subject_type: Option<String>,
    /// The subject's key.
    pub subject_id: Option<crate::SubjectKey>,
    /// The context model's morph name.
    pub context_type: Option<String>,
    /// The context model's key.
    pub context_id: Option<crate::ContextKey>,
    /// The context key.
    pub context_key: Option<String>,
    /// The context label (a snapshot).
    pub context_label: Option<String>,
    /// The latest actor's morph name.
    pub actor_type: Option<String>,
    /// The latest actor's key.
    pub actor_id: Option<crate::HostKey>,
    /// How many events collapsed into it.
    #[default]
    pub count: i64,
    /// The latest event's data (plus `_notifications` meta).
    pub data: Value,
    /// The title snapshot.
    pub title: String,
    /// The url snapshot.
    pub url: Option<String>,
    /// The collapse key while it is open.
    pub open_key: Option<String>,
    /// Until when it collapses.
    pub collapse_until: Option<Timestamp>,
    /// The reminder it came from.
    pub reminder_id: Option<crate::NotificationId>,
    /// The first event.
    pub first_event_at: Timestamp,
    /// The latest event.
    pub last_event_at: Timestamp,
    /// When it was read.
    pub read_at: Option<Timestamp>,
    /// When it was archived.
    pub archived_at: Option<Timestamp>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
}

impl InboxItem {
    /// Live (not deleted) items.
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

    /// The context, if any.
    pub fn context_reference(&self) -> Option<ContextReference> {
        Some(ContextReference {
            key: self.context_key.clone()?,
            label: self.context_label.clone().unwrap_or_default(),
            kind: self.context_type.clone(),
            id: self.context_id,
        })
    }

    /// The data, as an object.
    pub fn data_map(&self) -> Map<String, Value> {
        super::object(&self.data)
    }

    /// Whether it was read.
    pub fn is_read(&self) -> bool {
        self.read_at.is_some()
    }

    /// Whether it was archived.
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}

/// The factory of [`InboxItem`] rows.
#[factory(InboxItem)]
pub struct InboxItemFactory;

impl InboxItemFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<InboxItem> {
        let now = crate::now();
        create!(InboxItem {
            recipient_type: "user",
            recipient_id: crate::key_types::placeholder::<crate::HostKey>(fake),
            kind: "general.notice",
            category: "general",
            priority: Priority::Normal,
            count: 1_i64,
            data: json!({}),
            title: fake.sentence(),
            first_event_at: now,
            last_event_at: now,
        })
    }

    /// For `recipient`.
    #[must_use]
    pub fn for_recipient(self, recipient: &ModelRef) -> Self {
        let (kind, id) = (
            recipient.kind.clone(),
            crate::key_types::user_key(&recipient.id).unwrap_or_else(crate::HostModelKey::unmatched),
        );
        self.state(move |item, _| item.recipient_type(&kind).recipient_id(id))
    }

    /// Read now.
    #[must_use]
    pub fn read(self) -> Self {
        self.state(|item, _| item.read_at(Some(crate::now())))
    }

    /// Archived now.
    #[must_use]
    pub fn archived(self) -> Self {
        self.state(|item, _| item.archived_at(Some(crate::now())))
    }
}
