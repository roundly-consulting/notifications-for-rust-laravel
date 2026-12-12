//! Input and output structs of the actions (the PHP twin's DTOs).

use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::enums::{Channel, InboxOutcome, MailOutcome};
use crate::error::NotificationsError;
use crate::host::Context;
use crate::recipients::Recipients;
use crate::reminders::EscalationRule;
use crate::time::Duration;
use crate::types::ReminderReference;

/// One send: a type, its recipients, and what it is about (PHP `SendNotificationData`).
#[derive(Clone, Debug)]
#[must_use]
pub struct SendNotification {
    /// The type key.
    pub kind: String,
    /// What it is about.
    pub subject: Option<ModelRef>,
    /// Who receives it.
    pub recipients: Recipients,
    /// Its data (JSON scalars, arrays and objects).
    pub data: Map<String, Value>,
    /// Who acted.
    pub actor: Option<ModelRef>,
    /// Its context (the type's own when `None`).
    pub context: Option<Context>,
    /// A key that makes a replay a no-op per recipient.
    pub idempotency_key: Option<String>,
    /// Escalations armed when nobody acknowledges.
    pub escalations: Vec<EscalationRule>,
    pub(crate) escalation_level: i64,
    pub(crate) reminder_id: Option<crate::NotificationId>,
    pub(crate) reminder: Option<ReminderReference>,
    pub(crate) problem: Option<NotificationsError>,
}

impl SendNotification {
    /// The escalation level (0 for a first send).
    #[must_use]
    pub fn escalation_level(&self) -> i64 {
        self.escalation_level
    }

    /// Whether a reminder or escalation fired this send.
    #[must_use]
    pub fn is_reminder(&self) -> bool {
        self.reminder.is_some()
    }

    /// A send of `kind` to `recipients`.
    pub fn new(kind: impl Into<String>, recipients: impl Into<Recipients>) -> Self {
        Self {
            kind: kind.into(),
            subject: None,
            recipients: recipients.into(),
            data: Map::new(),
            actor: None,
            context: None,
            idempotency_key: None,
            escalations: Vec::new(),
            escalation_level: 0,
            reminder_id: None,
            reminder: None,
            problem: None,
        }
    }

    /// About `subject`.
    pub fn about(mut self, subject: ModelRef) -> Self {
        self.subject = Some(subject);
        self
    }

    /// With `data`.
    pub fn data(mut self, data: Map<String, Value>) -> Self {
        self.data = data;
        self
    }

    /// With one data value.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.data.insert(key.into(), value.into());
        self
    }

    /// Done by `actor`.
    pub fn by(mut self, actor: ModelRef) -> Self {
        self.actor = Some(actor);
        self
    }

    /// In `context`.
    pub fn in_context(mut self, context: impl Into<Context>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// Once per recipient for `key`.
    pub fn idempotent(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Escalates to `to` after `after` (an ISO 8601 or friendly duration) unless acknowledged.
    pub fn escalate(mut self, after: &str, to: impl Into<Recipients>, kind: Option<&str>) -> Self {
        match Duration::lenient(after) {
            Some(delay) => self.escalations.push(EscalationRule {
                after: delay,
                to: to.into(),
                kind: kind.map(str::to_owned),
                after_reminders: None,
            }),
            None => {
                self.problem.get_or_insert(NotificationsError::InvalidEscalationDelay {
                    value: after.to_owned(),
                });
            }
        }
        self
    }
}

/// What happened for one recipient.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientOutcome {
    /// The recipient.
    pub recipient: ModelRef,
    /// The inbox outcome.
    pub inbox: InboxOutcome,
    /// The mail outcome.
    pub mail: MailOutcome,
    /// The inbox item written.
    pub inbox_item_id: Option<crate::NotificationId>,
    /// The delivery written.
    pub delivery_id: Option<crate::NotificationId>,
}

/// What a send did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendResult {
    /// The type key.
    pub kind: String,
    /// Per recipient (empty when queued).
    pub outcomes: Vec<RecipientOutcome>,
    /// How many recipients were handed to fan-out jobs.
    pub queued: usize,
}

impl SendResult {
    /// The outcomes with inbox outcome `outcome`.
    #[must_use]
    pub fn inbox(&self, outcome: InboxOutcome) -> Vec<&RecipientOutcome> {
        self.outcomes.iter().filter(|o| o.inbox == outcome).collect()
    }

    /// The outcomes with mail outcome `outcome`.
    #[must_use]
    pub fn mail(&self, outcome: MailOutcome) -> Vec<&RecipientOutcome> {
        self.outcomes.iter().filter(|o| o.mail == outcome).collect()
    }

    /// The recipients reached (not skipped for access or as a replay).
    #[must_use]
    pub fn recipients(&self) -> Vec<ModelRef> {
        self.outcomes
            .iter()
            .filter(|o| !matches!(o.inbox, InboxOutcome::NoAccess | InboxOutcome::Duplicate))
            .map(|o| o.recipient.clone())
            .collect()
    }

    /// The skipped outcomes.
    #[must_use]
    pub fn skipped(&self) -> Vec<&RecipientOutcome> {
        self.outcomes
            .iter()
            .filter(|o| matches!(o.inbox, InboxOutcome::NoAccess | InboxOutcome::Duplicate))
            .collect()
    }
}

/// An inbox entry of a type written straight to one recipient, outside the mail pipeline (PHP
/// `InboxMessage`, what the `inbox` notification channel records). The type renders it; access
/// and the inbox preference apply, and it collapses like a send.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[must_use]
pub struct InboxMessage {
    /// The type key.
    pub kind: String,
    /// What it is about.
    pub subject: Option<ModelRef>,
    /// Who acted.
    pub actor: Option<ModelRef>,
    /// Its context.
    pub context: Option<Context>,
    /// Its data.
    pub data: Map<String, Value>,
}

impl InboxMessage {
    /// A message of `kind`.
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            subject: None,
            actor: None,
            context: None,
            data: Map::new(),
        }
    }

    /// About `subject`.
    pub fn about(mut self, subject: ModelRef) -> Self {
        self.subject = Some(subject);
        self
    }

    /// Done by `actor`.
    pub fn by(mut self, actor: ModelRef) -> Self {
        self.actor = Some(actor);
        self
    }

    /// In `context`.
    pub fn in_context(mut self, context: impl Into<Context>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// With `data`.
    pub fn with(mut self, data: Map<String, Value>) -> Self {
        self.data = data;
        self
    }
}

/// One channel switch for a type or category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelSwitch {
    /// The channel.
    pub channel: Channel,
    /// On, off, or back to the default (`None`).
    pub enabled: Option<bool>,
}

/// What `sweep` did, per part.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SweepReport {
    /// Due deliveries dispatched.
    pub deliveries: u64,
    /// Digest runs started.
    pub digests: u64,
    /// Reminders fired.
    pub reminders: u64,
    /// Escalations fired.
    pub escalations: u64,
    /// Stale claims expired.
    pub expired: u64,
}

/// The sweep's parts, for `--only`.
pub const SWEEP_PARTS: [&str; 5] = ["claims", "deliveries", "digests", "reminders", "escalations"];

/// What `prune` deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneReport {
    /// Inbox items.
    pub inbox_items: u64,
    /// Deliveries.
    pub deliveries: u64,
    /// Digest runs.
    pub digest_runs: u64,
    /// Reminders.
    pub reminders: u64,
    /// Receipts.
    pub receipts: u64,
}

impl PruneReport {
    /// Every row deleted.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.inbox_items + self.deliveries + self.digest_runs + self.reminders + self.receipts
    }
}
