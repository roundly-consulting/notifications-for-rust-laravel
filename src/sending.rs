//! The send pipeline's building blocks (PHP `PreparedSend`, `SendValidation`, `Receipts`,
//! `RecordInboxItemAction`, `QueueMailDeliveryAction`, `DeliverToRecipientAction`).

use std::sync::Arc;

use laravel::db::{self, values};
use laravel::model::{create, update};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::config::NotificationsConfig;
use crate::data::{RecipientOutcome, SendNotification};
use crate::enums::{Channel, DeliveryStatus, DigestFrequency, InboxOutcome, MailOutcome, MailStrategy, Priority};
use crate::error::{NotificationsError, Result};
use crate::events::{InboxItemCreated, InboxItemUpdated, NotificationMailHeld, RecipientSkipped};
use crate::host::{ContextReference, Host, HostModels, identity, is_trashed, resolve_context};
use crate::jobs::DeliverMailJob;
use crate::key_types::{HostKey, HostModelKey, SubjectKey, subject_key, user_key};
use crate::models::{InboxItem, NotificationDelivery, NotificationReceipt};
use crate::preferences;
use crate::types::{NotificationPayload, NotificationType, ReminderReference, TypeRegistry, strategy_of, window_of};
use crate::{keys, mail, time};

/// The key under which escalation and reminder metadata ride in stored data.
pub(crate) const META: &str = "_notifications";

/// The source of a typed delivery.
pub(crate) const SOURCE_TYPE: &str = "type";

const ATTEMPTS: u32 = 3;

/// A validated send, shared by every recipient.
#[derive(Clone)]
pub(crate) struct PreparedSend {
    pub kind: Arc<dyn NotificationType>,
    pub subject: Option<Host>,
    /// The subject as loaded, trashed or not: recipients resolve against it (PHP passes
    /// `$subject ?? $data->subject`), while access checks see only `subject`.
    pub loaded_subject: Option<Host>,
    pub subject_given: bool,
    pub data: Map<String, Value>,
    pub actor: Option<Host>,
    pub context: Option<ContextReference>,
    pub idempotency_key: Option<String>,
    pub escalation_level: i64,
    pub reminder_id: Option<crate::NotificationId>,
    pub reminder: Option<ReminderReference>,
    pub at: Timestamp,
}

impl PreparedSend {
    pub fn lane(&self) -> String {
        keys::lane(self.escalation_level)
    }

    pub fn subject_identity(&self) -> Option<String> {
        self.subject.as_ref().map(|subject| identity(&subject.reference()))
    }

    pub fn payload(
        &self,
        recipient: &Host,
        channel: Channel,
        count: i64,
        first_at: Option<Timestamp>,
    ) -> NotificationPayload {
        NotificationPayload {
            kind: self.kind.key().to_owned(),
            recipient: Arc::clone(recipient),
            subject: self.subject.clone(),
            subject_key: self
                .subject
                .as_ref()
                .and_then(|subject| subject_key(&subject.reference().id)),
            actor: self.actor.clone(),
            context: self.context.clone(),
            data: self.data.clone(),
            count,
            first_at: first_at.unwrap_or(self.at),
            last_at: self.at,
            channel,
            escalated: self.escalation_level > 0,
            reminder: self.reminder.clone(),
        }
    }

    /// The data as stored, with escalation and reminder metadata (PHP `DeliveryPayloads::stored`).
    pub fn stored(&self) -> Value {
        let mut meta = Map::new();
        if self.escalation_level > 0 {
            meta.insert("escalation".into(), json!(self.escalation_level));
        }
        if let Some(reminder) = &self.reminder {
            meta.insert(
                "reminder".into(),
                json!({
                    "id": reminder.id,
                    "rule": reminder.rule,
                    "offset": reminder.offset,
                    "due_at": time::iso8601(reminder.due_at),
                    "level": reminder.level,
                }),
            );
        }
        let mut data = self.data.clone();
        if !meta.is_empty() {
            let mut merged = match data.get(META) {
                Some(Value::Object(existing)) => existing.clone(),
                _ => Map::new(),
            };
            for (key, value) in meta {
                merged.entry(key).or_insert(value);
            }
            data.insert(META.into(), Value::Object(merged));
        }
        Value::Object(data)
    }
}

/// Stored data split into the host's data and the package's metadata.
pub(crate) fn split_stored(stored: &Value) -> (Map<String, Value>, bool, Option<ReminderReference>) {
    let mut data = crate::models::object(stored);
    let meta = match data.remove(META) {
        Some(Value::Object(meta)) => meta,
        _ => Map::new(),
    };
    let escalated = meta
        .get("escalation")
        .and_then(Value::as_i64)
        .is_some_and(|level| level > 0);
    let reminder = meta.get("reminder").and_then(|stored| {
        let id = match stored.get("id")? {
            Value::Number(id) => crate::NotificationId::from_ref(&id.as_i64()?.into())?,
            Value::String(id) => crate::key_types::notification_id(id)?,
            _ => return None,
        };
        let due = stored.get("due_at")?.as_str()?;
        let due_at = due.parse::<Timestamp>().ok()?;
        Some(ReminderReference {
            id,
            rule: stored.get("rule").and_then(Value::as_str).map(str::to_owned),
            offset: stored.get("offset").and_then(Value::as_str).map(str::to_owned),
            due_at,
            level: stored.get("level").and_then(Value::as_i64).unwrap_or(0),
        })
    });
    (data, escalated, reminder)
}

/// The key of a user (recipient, actor, acknowledger) in `role`, as this build stores it, or the
/// configuration error the PHP twin raises for a key of another type.
pub(crate) fn key_of(reference: &ModelRef, role: &str) -> Result<HostKey> {
    checked_key(reference, role)
}

/// The key of a context model, as this build stores it, or the configuration error.
pub(crate) fn context_key_of(reference: &ModelRef) -> Result<crate::ContextKey> {
    checked_key(reference, "context")
}

/// The key of a subject, as this build stores it, or the configuration error.
pub(crate) fn subject_key_of(reference: &ModelRef) -> Result<SubjectKey> {
    checked_key(reference, "subject")
}

fn checked_key<K: HostModelKey>(reference: &ModelRef, role: &str) -> Result<K> {
    K::from_ref(&reference.id).ok_or_else(|| {
        // PHP `keyTypeKeyFor`: a blank subject / context setting follows `key_type`, so that is
        // the setting to fix.
        let config = NotificationsConfig::current();
        let (key, built) = match role {
            "subject" if !config.subject_key_type.trim().is_empty() => {
                ("notifications.subject_key_type", crate::subject_key_type())
            }
            "context" if !config.context_key_type.trim().is_empty() => {
                ("notifications.context_key_type", crate::context_key_type())
            }
            "subject" => ("notifications.key_type", crate::subject_key_type()),
            "context" => ("notifications.key_type", crate::context_key_type()),
            _ => ("notifications.key_type", crate::host_key_type()),
        };
        NotificationsError::InvalidConfiguration(format!(
            "The {} key does not match configuration value [{key}] ({built}). Set [{key}] to the key type of {}.",
            reference.kind, reference.kind
        ))
    })
}

/// The data, checked to fit (PHP `Payloads::assertJson`): its JSON (with PHP's escaped slashes)
/// at most `max_data_bytes`.
pub(crate) fn assert_data(data: &Map<String, Value>, config: &NotificationsConfig) -> Result<()> {
    let encoded = serde_json::to_string(data).map_err(|_| NotificationsError::InvalidData { path: "data".into() })?;
    let bytes = encoded.len() + encoded.matches('/').count();
    let max = usize::try_from(config.max_data_bytes.get()).unwrap_or(usize::MAX);
    if bytes > max {
        return Err(NotificationsError::DataTooLarge { bytes, max });
    }
    Ok(())
}

/// PHP `Str::limit($value, 250)`.
pub(crate) fn limit(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let cut: String = value.chars().take(max).collect();
    format!("{}...", cut.trim_end())
}

/// The model, unless it is soft deleted and the type doesn't allow that (PHP `Subjects::present`).
pub(crate) fn present(kind: &dyn NotificationType, subject: Option<Host>) -> Option<Host> {
    subject.filter(|subject| !is_trashed(subject) || kind.allows_trashed_subject())
}

/// Whether `recipient` may see the subject (PHP `Access::allows`).
pub(crate) async fn allows(
    kind: &dyn NotificationType,
    recipient: &Host,
    subject: Option<&Host>,
    subject_given: bool,
) -> Result<bool> {
    match subject {
        None => Ok(!subject_given),
        Some(subject) => kind.can_access(recipient, Some(subject)).await,
    }
}

/// Validates a send and prepares what every recipient shares.
pub(crate) async fn prepare(
    input: &SendNotification,
    types: &TypeRegistry,
    models: &HostModels,
    config: &NotificationsConfig,
) -> Result<PreparedSend> {
    if let Some(problem) = &input.problem {
        return Err(problem.clone());
    }
    let kind = types.find(&input.kind)?;
    if let Some(subject) = &input.subject {
        match kind.subject() {
            None => {
                return Err(NotificationsError::UnexpectedSubject {
                    kind: kind.key().to_owned(),
                    given: subject.kind.clone(),
                });
            }
            Some(expected) if expected != subject.kind => {
                return Err(NotificationsError::InvalidSubject {
                    kind: kind.key().to_owned(),
                    expected: expected.to_owned(),
                    given: subject.kind.clone(),
                });
            }
            Some(_) => {}
        }
    }
    if !input.escalations.is_empty() && input.subject.is_none() {
        return Err(NotificationsError::SubjectRequired {
            kind: kind.key().to_owned(),
        });
    }
    assert_data(&input.data, config)?;
    if let Some(subject) = &input.subject {
        subject_key_of(subject)?;
    }
    if let Some(actor) = &input.actor {
        key_of(actor, "actor")?;
    }
    let loaded_subject = match &input.subject {
        Some(subject) => models.load(subject).await?,
        None => None,
    };
    let subject = present(kind.as_ref(), loaded_subject.clone());
    let context = match &input.context {
        Some(context) => resolve_context(Some(context), models).await?,
        None => resolve_context(kind.context(subject.as_ref()).as_ref(), models).await?,
    };
    for escalation in &input.escalations {
        escalation.to.to_stored()?;
        if let Some(other) = &escalation.kind
            && types.get(other).is_none_or(|other| other.subject() != kind.subject())
        {
            return Err(NotificationsError::InvalidEscalationType {
                kind: kind.key().to_owned(),
                escalation: other.clone(),
            });
        }
    }
    let actor = match &input.actor {
        Some(actor) => models.load(actor).await?,
        None => None,
    };
    Ok(PreparedSend {
        kind,
        subject,
        loaded_subject,
        subject_given: input.subject.is_some(),
        data: input.data.clone(),
        actor,
        context,
        idempotency_key: input.idempotency_key.clone(),
        escalation_level: input.escalation_level,
        reminder_id: input.reminder_id,
        reminder: input.reminder.clone(),
        at: crate::now(),
    })
}

/// Records the idempotency receipt; `false` when this recipient already got this key.
pub(crate) async fn claim_receipt(key: &str, recipient: &ModelRef) -> Result<bool> {
    let row = values! {
        key: keys::receipt(key),
        recipient_type: recipient.kind.clone(),
        recipient_id: key_of(recipient, "recipient")?,
        created_at: crate::now(),
    };
    // A string-keyed table gets its key here: a raw insert doesn't run the model's key source.
    #[cfg(not(primary_ids = "bigint"))]
    let row = row.set("id", crate::key_types::new_id());
    let inserted = db::table("notification_receipts").insert_or_ignore(row).await?;
    Ok(inserted > 0)
}

/// Whether every recipient already holds a receipt for `key` (a replayed fan-out).
pub(crate) async fn reached_all(key: &str, recipients: &[Host]) -> Result<bool> {
    let key = keys::receipt(key);
    if NotificationReceipt::query()
        .filter(NotificationReceipt::key.eq(key.clone()))
        .first()
        .await?
        .is_none()
    {
        return Ok(false);
    }
    let mut by_type: Vec<(String, Vec<HostKey>)> = Vec::new();
    for recipient in recipients {
        let reference = recipient.reference();
        let Some(id) = user_key(&reference.id) else { continue };
        match by_type.iter_mut().find(|(kind, _)| *kind == reference.kind) {
            Some((_, ids)) => ids.push(id),
            None => by_type.push((reference.kind, vec![id])),
        }
    }
    for (kind, mut ids) in by_type {
        ids.sort_unstable();
        ids.dedup();
        for chunk in ids.chunks(1000) {
            let reached = NotificationReceipt::query()
                .filter(NotificationReceipt::key.eq(key.clone()))
                .filter(NotificationReceipt::recipient_type.eq(kind.clone()))
                .filter(NotificationReceipt::recipient_id.is_in(chunk.to_vec()))
                .count()
                .await?;
            if usize::try_from(reached).unwrap_or(0) < chunk.len() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The title snapshot (PHP `Snapshots::title`): rendered in the recipient's locale.
fn title(send: &PreparedSend, payload: &NotificationPayload) -> String {
    let title = mail::in_locale(&payload.recipient, || send.kind.title(payload));
    limit(if title.is_empty() { send.kind.label() } else { title }.as_str(), 250)
}

fn url(send: &PreparedSend, payload: &NotificationPayload) -> Option<String> {
    mail::safe_url(mail::in_locale(&payload.recipient, || send.kind.url(payload)).as_deref())
}

/// Attempts of one delivery transaction (PHP `DeliverToRecipientAction`).
const DELIVERY_ATTEMPTS: u32 = 3;

async fn retrying<T, F, Fut>(mut step: F) -> Result<T>
where
    T: Send + 'static,
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    let mut attempt = 1;
    loop {
        let future = step();
        let outcome = db::transaction(async move |_| future.await.map_err(NotificationsError::into_framework))
            .await
            .map_err(NotificationsError::from);
        match outcome {
            Err(error) if error.is_unique_violation() && attempt < ATTEMPTS => attempt += 1,
            other => return other,
        }
    }
}

/// Writes the inbox item, collapsing into an open one within the window.
pub(crate) async fn record_inbox(send: &PreparedSend, recipient: &Host) -> Result<(InboxOutcome, InboxItem)> {
    let send = send.clone();
    let recipient = Arc::clone(recipient);
    Box::pin(retrying(move || {
        let send = send.clone();
        let recipient = Arc::clone(&recipient);
        async move { record_inbox_step(&send, &recipient).await }
    }))
    .await
}

async fn record_inbox_step(send: &PreparedSend, recipient: &Host) -> Result<(InboxOutcome, InboxItem)> {
    let window = window_of(send.kind.as_ref())?;
    let reference = recipient.reference();
    let key = keys::collapse(
        &identity(&reference),
        send.kind.key(),
        send.subject_identity().as_deref(),
        send.context.as_ref().map(|context| context.key.as_str()),
        &send.lane(),
    );
    let now = send.at;
    if window.is_some() {
        let open = InboxItem::query()
            .filter(InboxItem::open_key.eq(key.clone()))
            .lock_for_update()
            .first()
            .await?;
        if let Some(item) = open {
            if item.deleted_at.is_none()
                && item.archived_at.is_none()
                && item.collapse_until.is_some_and(|until| now < until)
            {
                return collapse(item, send, recipient).await;
            }
            update!(InboxItem::query().filter(InboxItem::id.eq(item.id)) { open_key: None::<String> }).await?;
        }
    }
    let payload = send.payload(recipient, Channel::Inbox, 1, None);
    let subject = send.subject.as_ref().map(|subject| subject.reference());
    let actor = send.actor.as_ref().map(|actor| actor.reference());
    let collapse_until = window.map(|window| time::add(now, &window));
    let item = create!(InboxItem {
        recipient_type: reference.kind.clone(),
        recipient_id: key_of(&reference, "recipient")?,
        kind: send.kind.key().to_owned(),
        category: send.kind.category(),
        priority: send.kind.priority(),
        subject_type: subject.as_ref().map(|subject| subject.kind.clone()),
        subject_id: subject.as_ref().and_then(|subject| subject_key(&subject.id)),
        context_type: send.context.as_ref().and_then(|context| context.kind.clone()),
        context_id: send.context.as_ref().and_then(|context| context.id),
        context_key: send.context.as_ref().map(|context| context.key.clone()),
        context_label: send.context.as_ref().map(|context| context.label.clone()),
        actor_type: actor.as_ref().map(|actor| actor.kind.clone()),
        actor_id: actor.as_ref().and_then(|actor| user_key(&actor.id)),
        count: 1_i64,
        data: send.stored(),
        title: title(send, &payload),
        url: url(send, &payload),
        open_key: window.map(|_| key.clone()),
        collapse_until: collapse_until,
        reminder_id: send.reminder_id,
        first_event_at: now,
        last_event_at: now,
    })
    .await?;
    InboxItemCreated { item: item.clone() }.dispatch().await?;
    Ok((InboxOutcome::Created, item))
}

async fn collapse(item: InboxItem, send: &PreparedSend, recipient: &Host) -> Result<(InboxOutcome, InboxItem)> {
    let previous = item.count;
    let count = previous + 1;
    let payload = send.payload(recipient, Channel::Inbox, count, Some(item.first_event_at));
    let title = title(send, &payload);
    let url = url(send, &payload);
    let reminder_id = send.reminder_id.or(item.reminder_id);
    let mut item = item;
    let data = send.stored();
    update!(item {
        count: count,
        last_event_at: send.at,
        data: data,
        read_at: None::<Timestamp>,
        title: title,
        url: url,
        reminder_id: reminder_id,
    })
    .await?;
    if let Some(actor) = &send.actor {
        let actor = actor.reference();
        let actor_id = user_key(&actor.id);
        update!(item {
            actor_type: Some(actor.kind.clone()),
            actor_id: actor_id
        })
        .await?;
    }
    InboxItemUpdated {
        item: item.clone(),
        previous_count: previous,
    }
    .dispatch()
    .await?;
    Ok((InboxOutcome::Collapsed, item))
}

/// Queues (or folds) the mail delivery.
pub(crate) async fn queue_mail(
    send: &PreparedSend,
    recipient: &Host,
    item: Option<&InboxItem>,
) -> Result<(MailOutcome, NotificationDelivery)> {
    let send = send.clone();
    let recipient = Arc::clone(recipient);
    let item_id = item.map(|item| item.id);
    Box::pin(retrying(move || {
        let send = send.clone();
        let recipient = Arc::clone(&recipient);
        async move { queue_mail_step(&send, &recipient, item_id).await }
    }))
    .await
}

async fn fold(
    delivery: NotificationDelivery,
    send: &PreparedSend,
    item_id: Option<crate::NotificationId>,
    full: bool,
) -> Result<NotificationDelivery> {
    let mut delivery = delivery;
    let events = delivery.events_count + 1;
    update!(delivery {
        events_count: events,
        last_event_at: send.at
    })
    .await?;
    if full {
        let data = send.stored();
        let inbox_item_id = item_id.or(delivery.inbox_item_id);
        update!(delivery {
            data: data,
            inbox_item_id: inbox_item_id
        })
        .await?;
        if let Some(actor) = &send.actor {
            let actor = actor.reference();
            let actor_id = user_key(&actor.id);
            update!(delivery {
                actor_type: Some(actor.kind.clone()),
                actor_id: actor_id
            })
            .await?;
        }
    }
    Ok(delivery)
}

#[allow(clippy::too_many_lines)] // One pass over the PHP twin's decision table.
async fn queue_mail_step(
    send: &PreparedSend,
    recipient: &Host,
    item_id: Option<crate::NotificationId>,
) -> Result<(MailOutcome, NotificationDelivery)> {
    let config = NotificationsConfig::current();
    let kind = send.kind.as_ref();
    let window = window_of(kind)?;
    let reference = recipient.reference();
    let key = keys::dedupe(
        &identity(&reference),
        kind.key(),
        send.subject_identity().as_deref(),
        send.context.as_ref().map(|context| context.key.as_str()),
        &send.lane(),
    );
    let now = send.at;
    if window.is_some() {
        let open = NotificationDelivery::query()
            .filter(NotificationDelivery::open_key.eq(key.clone()))
            .lock_for_update()
            .first()
            .await?;
        if let Some(delivery) = open {
            if delivery.deleted_at.is_none() {
                if delivery.status.is_open() {
                    return Ok((MailOutcome::Folded, fold(delivery, send, item_id, true).await?));
                }
                if matches!(delivery.status, DeliveryStatus::Sending | DeliveryStatus::Sent)
                    && delivery.window_ends_at.is_some_and(|ends| now < ends)
                {
                    return Ok((MailOutcome::Deduplicated, fold(delivery, send, item_id, false).await?));
                }
            }
            update!(NotificationDelivery::query().filter(NotificationDelivery::id.eq(delivery.id)) { open_key: None::<String> })
                .await?;
        }
    }
    let zone_name = preferences::timezone_of(recipient).await?;
    let zone = time::zone_or_utc(&zone_name);
    let quiet = preferences::quiet_hours(&reference, &config).await?;
    let urgent = kind.priority() == Priority::Urgent;
    let digest = if kind.priority() == Priority::Low && kind.digestible() {
        Some(preferences::digest(&reference, &config).await?)
    } else {
        None
    };
    let subject = send.subject.as_ref().map(|subject| subject.reference());
    let actor = send.actor.as_ref().map(|actor| actor.reference());
    let insert = async |status: DeliveryStatus,
                        send_after: Timestamp,
                        digest: Option<(DigestFrequency, String)>|
           -> Result<NotificationDelivery> {
        Ok(create!(NotificationDelivery {
            recipient_type: reference.kind.clone(),
            recipient_id: key_of(&reference, "recipient")?,
            kind: kind.key().to_owned(),
            channel: Channel::Mail,
            subject_type: subject.as_ref().map(|subject| subject.kind.clone()),
            subject_id: subject.as_ref().and_then(|subject| subject_key(&subject.id)),
            inbox_item_id: item_id,
            open_key: window.map(|_| key.clone()),
            window_ends_at: window.map(|window| time::add(now, &window)),
            events_count: 1_i64,
            first_event_at: now,
            last_event_at: now,
            actor_type: actor.as_ref().map(|actor| actor.kind.clone()),
            actor_id: actor.as_ref().and_then(|actor| user_key(&actor.id)),
            context_key: send.context.as_ref().map(|context| context.key.clone()),
            context_label: send.context.as_ref().map(|context| context.label.clone()),
            data: send.stored(),
            source: SOURCE_TYPE,
            attempts: 0_i64,
            status: status,
            send_after: Some(send_after),
            digest_frequency: digest.as_ref().map(|(frequency, _)| *frequency),
            digest_period: digest.map(|(_, period)| period),
        })
        .await?)
    };
    if let Some(digest) = digest.filter(|digest| digest.frequency != DigestFrequency::Off) {
        let (due, period) = digest_slot(
            now,
            &zone,
            digest.frequency,
            digest.time.as_deref(),
            quiet.as_ref(),
            &config,
        );
        let delivery = insert(DeliveryStatus::Digest, due, Some((digest.frequency, period))).await?;
        return Ok((MailOutcome::Digest, delivery));
    }
    let send_after = match window {
        Some(window) if !urgent && strategy_of(kind, &config) == MailStrategy::Trailing => time::add(now, &window),
        _ => now,
    };
    if !urgent && let Some(quiet) = quiet.as_ref().filter(|quiet| quiet.is_quiet(send_after, &zone)) {
        let until = quiet.end_after(send_after, &zone);
        let delivery = insert(DeliveryStatus::Held, until, None).await?;
        NotificationMailHeld {
            delivery: delivery.clone(),
            until,
        }
        .dispatch()
        .await?;
        return Ok((MailOutcome::Held, delivery));
    }
    let delivery = insert(DeliveryStatus::Pending, send_after, None).await?;
    Ok((MailOutcome::Pending, delivery))
}

/// The next digest slot for a frequency (PHP `DigestSchedule::next`).
pub(crate) fn digest_slot(
    now: Timestamp,
    zone: &laravel::time::tz::TimeZone,
    frequency: DigestFrequency,
    time_of_day: Option<&str>,
    quiet: Option<&time::QuietHours>,
    config: &NotificationsConfig,
) -> (Timestamp, String) {
    let weekday = time::weekday(&config.digest_weekly_day).unwrap_or(laravel::time::civil::Weekday::Monday);
    time::digest_slot(
        now,
        zone,
        frequency == DigestFrequency::Weekly,
        time_of_day.unwrap_or(&config.digest_time),
        weekday,
        quiet,
    )
}

/// Delivers one send to one recipient, in one transaction (PHP `DeliverToRecipientAction`).
pub(crate) async fn deliver_to_recipient(send: &PreparedSend, recipient: &Host) -> Result<RecipientOutcome> {
    let reference = recipient.reference();
    key_of(&reference, "recipient")?;
    let send = send.clone();
    let recipient = Arc::clone(recipient);
    // Three attempts, as PHP's `transaction(…, 3)`: a deadlock or serialization failure of the
    // outermost transaction runs the delivery again; inside a host transaction it runs once.
    db::transaction_with_attempts(DELIVERY_ATTEMPTS, async move |_| {
        Box::pin(deliver(&send, &recipient))
            .await
            .map_err(NotificationsError::into_framework)
    })
    .await
    .map_err(NotificationsError::from)
}

async fn deliver(send: &PreparedSend, recipient: &Host) -> Result<RecipientOutcome> {
    let config = NotificationsConfig::current();
    let reference = recipient.reference();
    let outcome = |inbox, mail| RecipientOutcome {
        recipient: reference.clone(),
        inbox,
        mail,
        inbox_item_id: None,
        delivery_id: None,
    };
    if let Some(key) = &send.idempotency_key
        && !claim_receipt(key, &reference).await?
    {
        return Ok(outcome(InboxOutcome::Duplicate, MailOutcome::Duplicate));
    }
    if !allows(send.kind.as_ref(), recipient, send.subject.as_ref(), send.subject_given).await? {
        RecipientSkipped {
            kind: send.kind.key().to_owned(),
            recipient: reference.clone(),
            reason: "no_access".into(),
        }
        .dispatch()
        .await?;
        return Ok(outcome(InboxOutcome::NoAccess, MailOutcome::NoAccess));
    }
    let map = preferences::channel_map(&reference).await?;
    let type_channels = send.kind.channels();
    let on = |channel| preferences::enabled_in(send.kind.as_ref(), channel, &map, &config);
    let mut result = outcome(
        if type_channels.contains(&Channel::Inbox) {
            InboxOutcome::Muted
        } else {
            InboxOutcome::NotInChannels
        },
        if type_channels.contains(&Channel::Mail) {
            MailOutcome::Muted
        } else {
            MailOutcome::NotInChannels
        },
    );
    let mut item = None;
    if on(Channel::Inbox) {
        let (written, row) = Box::pin(record_inbox(send, recipient)).await?;
        result.inbox = written;
        result.inbox_item_id = Some(row.id);
        item = Some(row);
    }
    if on(Channel::Mail) {
        let (written, delivery) = Box::pin(queue_mail(send, recipient, item.as_ref())).await?;
        result.mail = written;
        result.delivery_id = Some(delivery.id);
        if written == MailOutcome::Pending
            && delivery.status == DeliveryStatus::Pending
            && delivery.send_after.is_some_and(|after| after <= crate::now())
        {
            crate::delivery::dispatched(&[delivery.id]).await?;
            crate::jobs::queue(DeliverMailJob {
                delivery_id: delivery.id,
            })
            .await?;
        }
    }
    Ok(result)
}

/// The whole send (PHP `SendNotificationAction`).
pub(crate) async fn send(input: SendNotification) -> Result<crate::data::SendResult> {
    let config = NotificationsConfig::current();
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let send = prepare(&input, &types, &models, &config).await?;
    let references = input.recipients.resolve(send.loaded_subject.as_ref(), &models).await?;
    let recipients =
        crate::recipients::normalise(references, input.actor.as_ref(), send.kind.notify_actor(), &models).await?;
    let kind = send.kind.key().to_owned();
    let fan_out = usize::try_from(config.fan_out_queue_above.get()).unwrap_or(usize::MAX);
    if recipients.len() > fan_out && config.queue_enabled {
        let replay = match &input.idempotency_key {
            Some(key) => reached_all(key, &recipients).await?,
            None => false,
        };
        let key = input
            .idempotency_key
            .clone()
            // PHP's `'fanout:'.Str::ulid()` prints upper case; Laravel Rust 0.4's `Ulid` lower.
            .unwrap_or_else(|| format!("fanout:{}", laravel::str::ulid().to_string().to_ascii_uppercase()));
        let chunk = usize::try_from(config.fan_out_chunk.get()).unwrap_or(500).max(1);
        for group in recipients.chunks(chunk) {
            crate::jobs::queue(crate::jobs::DeliverToRecipientsJob {
                kind: kind.clone(),
                subject: input.subject.clone(),
                recipients: group.iter().map(|recipient| recipient.reference()).collect(),
                data: send.data.clone(),
                actor: input.actor.clone(),
                context: send.context.clone(),
                idempotency_key: Some(key.clone()),
                escalation_level: send.escalation_level,
                reminder_id: send.reminder_id,
                reminder: send.reminder.clone(),
            })
            .await?;
        }
        if !replay {
            arm(&send, &input).await?;
        }
        return Ok(crate::data::SendResult {
            kind,
            outcomes: Vec::new(),
            queued: recipients.len(),
        });
    }
    let mut outcomes = Vec::with_capacity(recipients.len());
    for recipient in &recipients {
        outcomes.push(Box::pin(deliver_to_recipient(&send, recipient)).await?);
    }
    let replay = !outcomes.is_empty() && outcomes.iter().all(|outcome| outcome.inbox == InboxOutcome::Duplicate);
    if !replay {
        arm(&send, &input).await?;
    }
    Ok(crate::data::SendResult {
        kind,
        outcomes,
        queued: 0,
    })
}

async fn arm(send: &PreparedSend, input: &SendNotification) -> Result<()> {
    if !input.escalations.is_empty()
        && let Some(subject) = &send.subject
    {
        crate::remind::arm_for_send(send.kind.key(), &subject.reference(), input, send.at).await?;
    }
    Ok(())
}

/// A free-form inbox message (PHP `RecordInboxMessageAction`).
pub(crate) async fn inbox_message(
    recipient: &ModelRef,
    message: crate::data::InboxMessage,
) -> Result<Option<InboxItem>> {
    let config = NotificationsConfig::current();
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let kind = types.find(&message.kind)?;
    if let Some(subject) = &message.subject
        && kind.subject() != Some(subject.kind.as_str())
    {
        return Err(NotificationsError::InvalidSubject {
            kind: kind.key().to_owned(),
            expected: kind.subject().unwrap_or("-").to_owned(),
            given: subject.kind.clone(),
        });
    }
    key_of(recipient, "recipient")?;
    if let Some(subject) = &message.subject {
        subject_key_of(subject)?;
    }
    if let Some(actor) = &message.actor {
        key_of(actor, "actor")?;
    }
    let host = crate::host::require(recipient).await?;
    let given = message.subject.is_some();
    let loaded_subject = match &message.subject {
        Some(subject) => models.load(subject).await?,
        None => None,
    };
    let subject = present(kind.as_ref(), loaded_subject.clone());
    if !allows(kind.as_ref(), &host, subject.as_ref(), given).await?
        || !preferences::enabled(kind.as_ref(), Channel::Inbox, recipient, &config).await?
    {
        return Ok(None);
    }
    assert_data(&message.data, &config)?;
    let context = match &message.context {
        Some(context) => resolve_context(Some(context), &models).await?,
        None => resolve_context(kind.context(subject.as_ref()).as_ref(), &models).await?,
    };
    let actor = match &message.actor {
        Some(actor) => models.load(actor).await?,
        None => None,
    };
    let send = PreparedSend {
        kind,
        subject,
        loaded_subject,
        subject_given: given,
        data: message.data,
        actor,
        context,
        idempotency_key: None,
        escalation_level: 0,
        reminder_id: None,
        reminder: None,
        at: crate::now(),
    };
    Ok(Some(Box::pin(record_inbox(&send, &host)).await?.1))
}
