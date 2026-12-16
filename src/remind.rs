//! The reminder engine (PHP `ReminderRows`, `ReminderWriter`, `ReminderChains`, `Escalations`,
//! `Anchors`, the `Reminders/*` actions): rows keyed so one subject, type, rule and offset holds
//! one live row, claimed compare-and-set so two workers never fire one reminder.

use std::sync::Arc;

use laravel::db;
use laravel::model::{create, update};
use laravel::time::Timestamp;
use laravel::time::civil::DateTime;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::config::NotificationsConfig;
use crate::data::SendNotification;
use crate::enums::{CancelReason, ReminderKind, ReminderStatus};
use crate::error::{NotificationsError, Result};
use crate::events::{EscalationFired, ReminderCancelled, ReminderFired, ReminderRescheduled, ReminderScheduled};
use crate::host::{Host, HostModels, identity};
use crate::key_types::{subject_key, user_key};
use crate::models::NotificationReminder;
use crate::recipients::{Recipients, normalise};
use crate::reminders::{Direction, EscalationRule, ReminderRule};
use crate::sending::{allows, assert_data, key_of, present};
use crate::types::{NotificationType, ReminderReference, TypeRegistry};
use crate::{keys, time};

type Query = laravel::db::Builder<NotificationReminder>;

fn tx_error(error: NotificationsError) -> laravel::Error {
    laravel::Error::from(error)
}

async fn in_transaction<T, F, Fut>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send,
    Fut: Future<Output = Result<T>> + Send,
{
    db::transaction(async move |_| work().await.map_err(tx_error))
        .await
        .map_err(NotificationsError::from)
}

/// The rows of `subject` (of `kind`).
pub(crate) fn for_subject(subject: &ModelRef, kind: Option<&str>) -> Query {
    let mut query = NotificationReminder::query()
        .filter(NotificationReminder::subject_type.eq(subject.kind.clone()))
        .filter(
            NotificationReminder::subject_id
                .eq(subject_key(&subject.id).unwrap_or_else(crate::HostModelKey::unmatched)),
        );
    if let Some(kind) = kind {
        query = query.filter(NotificationReminder::notification_type.eq(kind.to_owned()));
    }
    query
}

async fn reload(id: crate::NotificationId) -> Result<Option<NotificationReminder>> {
    Ok(NotificationReminder::query().find(id).await?)
}

/// Ends a row with `reason` (and `status`, cancelled by default).
pub(crate) async fn cancel(row: &mut NotificationReminder, reason: CancelReason, status: ReminderStatus) -> Result<()> {
    update!(row {
        status: status,
        cancel_reason: Some(reason),
        active_key: None::<String>,
        claimed_at: None::<Timestamp>,
    })
    .await?;
    ReminderCancelled { reminder: row.clone() }.dispatch().await?;
    Ok(())
}

async fn reschedule(row: &mut NotificationReminder, due: Timestamp, anchor: Option<Timestamp>) -> Result<()> {
    update!(row {
        status: ReminderStatus::Pending,
        due_at: due,
        anchor_value: anchor,
        claimed_at: None::<Timestamp>,
    })
    .await?;
    ReminderRescheduled { reminder: row.clone() }.dispatch().await?;
    Ok(())
}

/// Cancels pending rows; the count.
pub(crate) async fn cancel_pending(
    subject: &ModelRef,
    kind: Option<&str>,
    reason: CancelReason,
    recipient: Option<&ModelRef>,
) -> Result<u64> {
    let mut query = for_subject(subject, kind).filter(NotificationReminder::status.eq(ReminderStatus::Pending));
    if let Some(recipient) = recipient {
        query = query
            .filter(NotificationReminder::recipient_type.eq(recipient.kind.clone()))
            .filter(NotificationReminder::recipient_id.eq(key_of(recipient, "recipient")?));
    }
    let rows = query.lock_for_update().get().await?;
    let count = rows.len() as u64;
    for mut row in rows {
        cancel(&mut row, reason, ReminderStatus::Cancelled).await?;
    }
    Ok(count)
}

/// The type's rule with `key`.
pub(crate) fn rule_of(kind: &dyn NotificationType, key: Option<&str>) -> Option<ReminderRule> {
    let key = key?;
    kind.reminders().into_iter().find(|rule| rule.rule_key() == key)
}

fn is_ad_hoc(rule: Option<&str>) -> bool {
    rule.is_some_and(|rule| rule.starts_with("adhoc:"))
}

/// An anchor attribute's instant (PHP `Anchors::read`): a timestamp, or a date-time string in the
/// app timezone.
pub(crate) fn anchor(subject: &Host, attribute: &str) -> Option<Timestamp> {
    let value = subject.attributes().get(attribute)?.as_str()?.trim().to_owned();
    if value.is_empty() {
        return None;
    }
    if let Ok(at) = value.parse::<Timestamp>() {
        return Timestamp::from_second(at.as_second()).ok();
    }
    let zone = NotificationsConfig::current().app_zone();
    let civil = value.parse::<DateTime>().ok().or_else(|| {
        value
            .parse::<laravel::time::civil::Date>()
            .ok()
            .map(|date| date.to_datetime(laravel::time::civil::Time::midnight()))
    })?;
    let at = zone.to_ambiguous_zoned_datetime(civil).compatible().ok()?.timestamp();
    Timestamp::from_second(at.as_second()).ok()
}

fn same(left: Option<Timestamp>, right: Option<Timestamp>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.as_second() == right.as_second(),
        (None, None) => true,
        _ => false,
    }
}

fn due_at(anchor: Timestamp, offset: &str) -> Timestamp {
    time::due_at(anchor, offset, &NotificationsConfig::current().app_zone())
}

fn next_due(rule: &ReminderRule, anchor: Timestamp, after: Timestamp) -> Option<Timestamp> {
    Some(
        rule.repeat()?
            .next_due(anchor, after, &NotificationsConfig::current().app_zone()),
    )
}

fn next_snoozed(rule: &ReminderRule, from: Timestamp, after: Timestamp) -> Option<Timestamp> {
    Some(
        rule.repeat()?
            .next_snoozed(from, after, &NotificationsConfig::current().app_zone()),
    )
}

fn minus_second(at: Timestamp) -> Timestamp {
    Timestamp::from_second(at.as_second() - 1).unwrap_or(at)
}

/// Inserts a row in its own savepoint; `None` when its active key is taken.
async fn insert_row(values: NewRow) -> Result<Option<NotificationReminder>> {
    let inserted = db::transaction(async move |_| {
        create!(NotificationReminder {
            kind: values.kind,
            notification_type: values.notification_type,
            rule: values.rule,
            subject_type: values.subject.kind.clone(),
            subject_id: subject_key(&values.subject.id).unwrap_or_else(crate::HostModelKey::unmatched),
            anchor: values.anchor,
            offset: values.offset,
            anchor_value: values.anchor_value,
            due_at: values.due_at,
            level: values.level,
            parent_id: values.parent_id,
            recipients: values.recipients,
            data: values.data,
            status: ReminderStatus::Pending,
            active_key: values.active_key,
            attempts: 0_i64,
            recipient_type: values.recipient.as_ref().map(|recipient| recipient.kind.clone()),
            recipient_id: values.recipient.as_ref().and_then(|recipient| user_key(&recipient.id)),
            snoozed_until: values.snoozed_until,
        })
        .await
    })
    .await;
    match inserted {
        Ok(row) => Ok(Some(row)),
        Err(error) if laravel::db::is_unique_violation(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

struct NewRow {
    kind: ReminderKind,
    notification_type: String,
    rule: Option<String>,
    subject: ModelRef,
    anchor: Option<String>,
    offset: Option<String>,
    anchor_value: Option<Timestamp>,
    due_at: Timestamp,
    level: i64,
    parent_id: Option<crate::NotificationId>,
    recipients: Option<Value>,
    data: Option<Value>,
    active_key: Option<String>,
    recipient: Option<ModelRef>,
    snoozed_until: Option<Timestamp>,
}

impl NewRow {
    fn new(kind: ReminderKind, notification_type: &str, subject: &ModelRef, due_at: Timestamp) -> Self {
        Self {
            kind,
            notification_type: notification_type.to_owned(),
            rule: None,
            subject: subject.clone(),
            anchor: None,
            offset: None,
            anchor_value: None,
            due_at,
            level: 0,
            parent_id: None,
            recipients: None,
            data: None,
            active_key: None,
            recipient: None,
            snoozed_until: None,
        }
    }
}

/// Writes (or moves) the one live row of a subject, type, rule and offset (PHP `ReminderWriter`).
// The PHP twin's upsert signature and steps.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn upsert(
    subject: &ModelRef,
    kind: &str,
    rule: &str,
    anchor_attribute: Option<&str>,
    offset: Option<&str>,
    anchor_value: Option<Timestamp>,
    due: Timestamp,
    recipients: Option<Value>,
    data: Option<Value>,
    keyed_by_offset: bool,
) -> Result<NotificationReminder> {
    let key = keys::reminder(
        &identity(subject),
        kind,
        rule,
        if keyed_by_offset { offset } else { None },
    );
    let mut attempt = 0;
    loop {
        attempt += 1;
        let existing = NotificationReminder::query()
            .filter(NotificationReminder::active_key.eq(key.clone()))
            .lock_for_update()
            .first()
            .await?;
        if let Some(mut existing) = existing.clone().filter(|row| row.status == ReminderStatus::Pending) {
            update!(existing {
                anchor: anchor_attribute.map(str::to_owned),
                offset: offset.map(str::to_owned),
                due_at: due,
                anchor_value: anchor_value,
                recipients: recipients.clone(),
                data: data.clone(),
            })
            .await?;
            ReminderRescheduled {
                reminder: existing.clone(),
            }
            .dispatch()
            .await?;
            return Ok(existing);
        }
        let mut waiting = for_subject(subject, Some(kind))
            .filter(NotificationReminder::kind.eq(ReminderKind::Reminder))
            .filter(NotificationReminder::rule.eq(rule.to_owned()))
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .filter(NotificationReminder::active_key.is_null());
        if keyed_by_offset {
            waiting = match offset {
                Some(offset) => waiting.filter(NotificationReminder::offset.eq(offset.to_owned())),
                None => waiting.filter(NotificationReminder::offset.is_null()),
            };
        }
        let active_key = if existing.is_none() { Some(key.clone()) } else { None };
        if let Some(mut waiting) = waiting.lock_for_update().first().await? {
            let (anchor, offset, recipients, data, active) = (
                anchor_attribute.map(str::to_owned),
                offset.map(str::to_owned),
                recipients.clone(),
                data.clone(),
                active_key.clone(),
            );
            let id = waiting.id;
            let written = db::transaction(async move |_| {
                NotificationReminder::query()
                    .filter(NotificationReminder::id.eq(id))
                    .update()
                    .anchor(anchor)
                    .offset(offset)
                    .due_at(due)
                    .anchor_value(anchor_value)
                    .recipients(recipients)
                    .data(data)
                    .active_key(active)
                    .await
            })
            .await;
            match written {
                Ok(_) => {}
                Err(error) if laravel::db::is_unique_violation(&error) && attempt < 3 => continue,
                Err(error) => return Err(error.into()),
            }
            waiting = reload(id).await?.unwrap_or(waiting);
            ReminderRescheduled {
                reminder: waiting.clone(),
            }
            .dispatch()
            .await?;
            return Ok(waiting);
        }
        let mut row = NewRow::new(ReminderKind::Reminder, kind, subject, due);
        row.rule = Some(rule.to_owned());
        row.anchor = anchor_attribute.map(str::to_owned);
        row.offset = offset.map(str::to_owned);
        row.anchor_value = anchor_value;
        row.recipients = recipients.clone();
        row.data = data.clone();
        row.active_key = active_key;
        match insert_row(row).await? {
            Some(row) => {
                ReminderScheduled { reminder: row.clone() }.dispatch().await?;
                return Ok(row);
            }
            None if attempt < 3 => {}
            None => {
                return Err(NotificationsError::InvalidReminder {
                    kind: kind.to_owned(),
                    reason: "a concurrent writer holds the reminder".into(),
                });
            }
        }
    }
}

fn subject_of(row: &NotificationReminder) -> ModelRef {
    ModelRef::new(row.subject_type.clone(), row.subject_id)
}

/// The send-chain key of a subject and type.
fn send_chain_key(subject: &ModelRef, kind: &str) -> String {
    keys::reminder(&identity(subject), kind, "send", Some("chain"))
}

fn stored_level(rule: &EscalationRule) -> Result<Value> {
    Ok(json!({"after": rule.after.to_iso(), "to": rule.to.to_stored()?, "type": rule.kind}))
}

/// Arms the first escalation of a send (PHP `Escalations::armForSend`).
pub(crate) async fn arm_for_send(
    kind: &str,
    subject: &ModelRef,
    input: &SendNotification,
    at: Timestamp,
) -> Result<()> {
    let Some(first) = input.escalations.first() else {
        return Ok(());
    };
    let chain: Vec<Value> = input.escalations.iter().map(stored_level).collect::<Result<_>>()?;
    let mut row = NewRow::new(ReminderKind::Escalation, kind, subject, time::add(at, &first.after));
    row.level = 1;
    row.recipients = chain.first().and_then(|level| level.get("to").cloned());
    row.data = Some(json!({"payload": Value::Object(input.data.clone()), "chain": chain}));
    row.active_key = Some(send_chain_key(subject, kind));
    insert_row(row).await?;
    Ok(())
}

/// Arms escalation level `index` of a reminder row.
async fn arm_level(
    root: &NotificationReminder,
    level: &EscalationRule,
    index: i64,
    subject: &ModelRef,
    from: Timestamp,
) -> Result<()> {
    let stored = if level.to.storable() {
        Some(level.to.to_stored()?)
    } else {
        None
    };
    let mut row = NewRow::new(
        ReminderKind::Escalation,
        &root.notification_type,
        subject,
        time::add(from, &level.after),
    );
    row.rule = root.rule.clone();
    row.parent_id = Some(root.id);
    row.level = index;
    row.recipients = stored;
    row.data = root.data.clone();
    row.active_key = Some(keys::escalation(&root.id.to_string(), index));
    row.recipient = root.recipient();
    insert_row(row).await?;
    Ok(())
}

/// Claims a due pending row (compare-and-set).
async fn claim(id: crate::NotificationId) -> Result<bool> {
    let now = crate::now();
    Ok(NotificationReminder::query()
        .filter(NotificationReminder::id.eq(id))
        .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
        .filter(NotificationReminder::due_at.le(now))
        .increment(NotificationReminder::attempts, 1)
        .status(ReminderStatus::Firing)
        .claimed_at(Some(now))
        .await?
        > 0)
}

async fn send(input: SendNotification) -> Result<()> {
    match crate::notifications().await {
        Ok(api) => {
            api.send(input).await?;
        }
        Err(_) => {
            Box::pin(crate::actions::SendNotification::new().execute(input)).await?;
        }
    }
    Ok(())
}

async fn subject_present(
    kind: &dyn NotificationType,
    row: &NotificationReminder,
    models: &HostModels,
) -> Result<Option<Host>> {
    Ok(present(kind, models.load(&subject_of(row)).await?))
}

/// Fires one reminder (PHP `FireReminderAction`); whether it sent.
pub(crate) async fn fire_reminder(
    id: crate::NotificationId,
    types: &TypeRegistry,
    models: &HostModels,
) -> Result<bool> {
    if !claim(id).await? {
        return Ok(false);
    }
    let Some(row) = reload(id).await? else { return Ok(false) };
    match Box::pin(fire_reminder_row(row.clone(), types, models)).await {
        Ok(fired) => Ok(fired),
        Err(error) => {
            give_back(row).await?;
            Err(error)
        }
    }
}

async fn give_back(row: NotificationReminder) -> Result<()> {
    let mut row = reload(row.id).await?.unwrap_or(row);
    if row.attempts >= 3 {
        cancel(&mut row, CancelReason::Unknown, ReminderStatus::Cancelled).await
    } else {
        update!(row {
            status: ReminderStatus::Pending,
            claimed_at: None::<Timestamp>
        })
        .await?;
        Ok(())
    }
}

#[allow(clippy::too_many_lines)] // The PHP twin's decision table, in its order.
async fn fire_reminder_row(mut row: NotificationReminder, types: &TypeRegistry, models: &HostModels) -> Result<bool> {
    let config = NotificationsConfig::current();
    let now = crate::now();
    let Some(kind) = types.get(&row.notification_type) else {
        cancel(&mut row, CancelReason::UnknownType, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    let ad_hoc = is_ad_hoc(row.rule.as_deref());
    let rule = if ad_hoc {
        None
    } else {
        rule_of(kind.as_ref(), row.rule.as_deref())
    };
    if !ad_hoc && rule.is_none() {
        cancel(&mut row, CancelReason::UnknownRule, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    let Some(subject) = subject_present(kind.as_ref(), &row, models).await? else {
        cancel(&mut row, CancelReason::SubjectDeleted, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    if let Some(rule) = rule.as_ref().filter(|rule| rule.repeats()) {
        return Box::pin(fire_repeating(row, rule, kind.as_ref(), &subject, now, &config)).await;
    }
    if let (Some(attribute), Some(offset)) = (row.anchor.clone(), row.offset.clone()) {
        let Some(current) = anchor(&subject, &attribute) else {
            cancel(&mut row, CancelReason::AnchorCleared, ReminderStatus::Cancelled).await?;
            return Ok(false);
        };
        if !same(Some(current), row.anchor_value) {
            let due = due_at(current, &offset);
            if due > now {
                reschedule(&mut row, due, Some(current)).await?;
            } else {
                cancel(&mut row, CancelReason::Passed, ReminderStatus::Cancelled).await?;
            }
            return Ok(false);
        }
    }
    if let Some(rule) = &rule
        && !rule.holds(&subject)
    {
        cancel(&mut row, CancelReason::Condition, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    let late = now > time::add(row.due_at, &config.max_lateness);
    if late && row.anchor_value.is_none_or(|anchor| anchor <= now) {
        cancel(&mut row, CancelReason::Late, ReminderStatus::Skipped).await?;
        return Ok(false);
    }
    let recipients = match &row.recipients {
        Some(stored) => Recipients::from_stored(stored),
        None => rule
            .as_ref()
            .and_then(|rule| rule.recipients().cloned())
            .unwrap_or_else(|| Recipients::users(Vec::new())),
    };
    let data = if let Some(Value::Object(data)) = &row.data {
        data.clone()
    } else {
        let mut data = Map::new();
        data.insert("reminder".into(), row.offset.clone().map_or(Value::Null, Value::String));
        data
    };
    let mut input = SendNotification::new(kind.key(), recipients)
        .data(data)
        .idempotent(format!("reminder:{}", row.id));
    if kind.subject().is_some() {
        input = input.about(subject.reference());
    }
    input.reminder_id = Some(row.id);
    input.reminder = Some(ReminderReference {
        id: row.id,
        rule: row.rule.clone(),
        offset: row.offset.clone(),
        due_at: row.due_at,
        level: 0,
    });
    Box::pin(send(input)).await?;
    update!(row {
        status: ReminderStatus::Sent,
        fired_at: Some(now),
        active_key: None::<String>,
        claimed_at: None::<Timestamp>,
    })
    .await?;
    if let Some(rule) = &rule
        && let Some(first) = rule.escalation_rules().first()
    {
        arm_level(&row, first, 1, &subject.reference(), now).await?;
    }
    ReminderFired { reminder: row }.dispatch().await?;
    Ok(true)
}

async fn fire_repeating(
    mut row: NotificationReminder,
    rule: &ReminderRule,
    kind: &dyn NotificationType,
    subject: &Host,
    now: Timestamp,
    config: &NotificationsConfig,
) -> Result<bool> {
    if let Some(attribute) = rule.anchor_attribute() {
        let current = anchor(subject, attribute);
        if current.is_none() || !same(current, row.anchor_value) {
            if retime(&mut row, rule, subject, current, now).await? == 0 {
                update!(row {
                    status: ReminderStatus::Pending,
                    claimed_at: None::<Timestamp>
                })
                .await?;
            }
            return Ok(false);
        }
    }
    if !rule.holds(subject) {
        cancel(&mut row, CancelReason::Condition, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    if let Some(end) = rule.end_for(subject)
        && row.due_at > end
    {
        cancel(&mut row, CancelReason::Passed, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    if now > time::add(row.due_at, &config.max_lateness) {
        let (rule, subject) = (rule.clone(), Arc::clone(subject));
        Box::pin(in_transaction(move || async move {
            let level = row.level;
            cancel(&mut row, CancelReason::Late, ReminderStatus::Skipped).await?;
            next(&row, &rule, &subject, now, level).await?;
            Ok(())
        }))
        .await?;
        return Ok(false);
    }
    let data = if let Some(Value::Object(data)) = &row.data {
        data.clone()
    } else {
        let mut data = Map::new();
        data.insert("reminder".into(), rule.interval().map_or(Value::Null, Value::String));
        data.insert("occurrence".into(), json!(row.level));
        data
    };
    let recipients = Recipients::from_stored(row.recipients.as_ref().unwrap_or(&json!([])));
    let mut input = SendNotification::new(kind.key(), recipients)
        .about(subject.reference())
        .data(data)
        .idempotent(format!("reminder:{}", row.id));
    input.reminder_id = Some(row.id);
    input.reminder = Some(ReminderReference {
        id: row.id,
        rule: row.rule.clone(),
        offset: row.offset.clone(),
        due_at: row.due_at,
        level: 0,
    });
    Box::pin(send(input)).await?;
    let (rule_owned, subject_owned, fired) = (rule.clone(), Arc::clone(subject), row.clone());
    let row = Box::pin(in_transaction(move || async move {
        let mut row = fired;
        let acknowledged = NotificationReminder::query()
            .filter(NotificationReminder::id.eq(row.id))
            .lock_for_update()
            .first()
            .await?
            .and_then(|fresh| fresh.acknowledged_at)
            .is_some();
        update!(row {
            status: ReminderStatus::Sent,
            fired_at: Some(now),
            active_key: None::<String>,
            claimed_at: None::<Timestamp>,
        })
        .await?;
        if !acknowledged {
            next(&row, &rule_owned, &subject_owned, now, row.level + 1).await?;
            for (index, level) in rule_owned.escalation_rules().iter().enumerate() {
                if level.after_reminders.unwrap_or(1) == row.level {
                    let index = i64::try_from(index).unwrap_or(0) + 1;
                    arm_level(&row, level, index, &subject_owned.reference(), now).await?;
                }
            }
        }
        Ok(row)
    }))
    .await?;
    ReminderFired { reminder: row }.dispatch().await?;
    Ok(true)
}

/// Fires one escalation level (PHP `FireEscalationAction`); whether it sent.
pub(crate) async fn fire_escalation(
    id: crate::NotificationId,
    types: &TypeRegistry,
    models: &HostModels,
) -> Result<bool> {
    if !claim(id).await? {
        return Ok(false);
    }
    let Some(row) = reload(id).await? else { return Ok(false) };
    match Box::pin(fire_escalation_row(row.clone(), types, models)).await {
        Ok(fired) => Ok(fired),
        Err(error) => {
            give_back(row).await?;
            Err(error)
        }
    }
}

fn chain_levels(row: &NotificationReminder) -> Option<Vec<EscalationRule>> {
    let chain = row.data.as_ref()?.get("chain")?.as_array()?;
    let mut levels = Vec::new();
    for level in chain {
        let after = level.get("after")?.as_str()?;
        // PHP's `is_array` holds for the stored spec, which is a JSON object.
        let to = level.get("to").filter(|to| to.is_object() || to.is_array())?;
        levels.push(EscalationRule {
            after: time::Duration::iso(after).unwrap_or_default(),
            to: Recipients::from_stored(to),
            kind: level.get("type").and_then(Value::as_str).map(str::to_owned),
            after_reminders: None,
        });
    }
    Some(levels)
}

#[allow(clippy::too_many_lines)] // The PHP twin's decision table, in its order.
async fn fire_escalation_row(mut row: NotificationReminder, types: &TypeRegistry, models: &HostModels) -> Result<bool> {
    let now = crate::now();
    let root = match row.parent_id {
        Some(parent) => NotificationReminder::query().find(parent).await?,
        None => None,
    };
    let Some(kind) = types.get(&row.notification_type) else {
        cancel(&mut row, CancelReason::UnknownType, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    if row.acknowledged_at.is_some() || root.as_ref().is_some_and(|root| root.acknowledged_at.is_some()) {
        cancel(&mut row, CancelReason::Acknowledged, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    let Some(subject) = subject_present(kind.as_ref(), &row, models).await? else {
        cancel(&mut row, CancelReason::SubjectDeleted, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    let rule = root
        .as_ref()
        .and_then(|root| rule_of(kind.as_ref(), root.rule.as_deref()));
    let levels = match &root {
        Some(_) => rule.as_ref().map(|rule| rule.escalation_rules().to_vec()),
        None => chain_levels(&row),
    };
    let Some(levels) = levels else {
        cancel(&mut row, CancelReason::UnknownRule, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    if let Some(rule) = &rule
        && !rule.holds(&subject)
    {
        cancel(&mut row, CancelReason::Condition, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    let index = usize::try_from(row.level - 1).ok();
    let Some(level) = index.and_then(|index| levels.get(index)).cloned() else {
        cancel(&mut row, CancelReason::UnknownRule, ReminderStatus::Cancelled).await?;
        return Ok(false);
    };
    let escalation_kind = level.kind.clone().unwrap_or_else(|| kind.key().to_owned());
    if !types.has(&escalation_kind) {
        cancel(&mut row, CancelReason::UnknownType, ReminderStatus::Cancelled).await?;
        return Ok(false);
    }
    let recipients = match &row.recipients {
        Some(stored) => Recipients::from_stored(stored),
        None => level.to.clone(),
    };
    let data = row.data.clone().unwrap_or_else(|| json!({}));
    let payload = if root.is_none() {
        data.get("payload").cloned().unwrap_or_else(|| json!({}))
    } else {
        data
    };
    let payload = match payload {
        Value::Object(payload) => payload,
        _ => Map::new(),
    };
    let mut input = SendNotification::new(escalation_kind, recipients)
        .about(subject.reference())
        .data(payload)
        .idempotent(format!("escalation:{}", row.id));
    input.escalation_level = row.level;
    input.reminder_id = Some(root.as_ref().map_or(row.id, |root| root.id));
    input.reminder = Some(ReminderReference {
        id: row.id,
        rule: row.rule.clone(),
        offset: root.as_ref().and_then(|root| root.offset.clone()),
        due_at: row.due_at,
        level: row.level,
    });
    Box::pin(send(input)).await?;
    let next_level = if rule.as_ref().is_some_and(ReminderRule::repeats) {
        None
    } else {
        usize::try_from(row.level)
            .ok()
            .and_then(|index| levels.get(index))
            .cloned()
    };
    let subject_ref = subject.reference();
    let fired = row.clone();
    let row = Box::pin(in_transaction(move || async move {
        let mut row = fired;
        let acknowledged = NotificationReminder::query()
            .filter(NotificationReminder::id.eq(row.id))
            .lock_for_update()
            .first()
            .await?
            .and_then(|fresh| fresh.acknowledged_at)
            .is_some();
        update!(row {
            status: ReminderStatus::Sent,
            fired_at: Some(now),
            active_key: None::<String>,
            claimed_at: None::<Timestamp>,
        })
        .await?;
        if let Some(next) = next_level.filter(|_| !acknowledged) {
            match &root {
                None => {
                    let mut chained = NewRow::new(
                        ReminderKind::Escalation,
                        &row.notification_type,
                        &subject_ref,
                        time::add(now, &next.after),
                    );
                    chained.level = row.level + 1;
                    chained.recipients = Some(next.to.to_stored()?);
                    chained.data = row.data.clone();
                    chained.active_key = Some(send_chain_key(&subject_ref, &row.notification_type));
                    insert_row(chained).await?;
                }
                Some(root) => arm_level(root, &next, row.level + 1, &subject_ref, now).await?,
            }
        }
        Ok(row)
    }))
    .await?;
    EscalationFired { reminder: row }.dispatch().await?;
    Ok(true)
}

/// Fires due rows (PHP `FireDueRemindersAction`): (reminders, escalations) fired.
pub(crate) async fn fire_due(kind: Option<ReminderKind>) -> Result<(u64, u64)> {
    let config = NotificationsConfig::current();
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let mut query = NotificationReminder::query()
        .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
        .filter(NotificationReminder::due_at.le(crate::now()));
    if let Some(kind) = kind {
        query = query.filter(NotificationReminder::kind.eq(kind));
    }
    let rows = query
        .order_by(NotificationReminder::due_at)
        .order_by(NotificationReminder::id)
        .limit(u64::try_from(config.reminder_batch.get()).unwrap_or(500))
        .get()
        .await?;
    let (mut reminders, mut escalations) = (0, 0);
    for row in rows {
        if row.kind == ReminderKind::Escalation {
            escalations += u64::from(reported(Box::pin(fire_escalation(row.id, &types, &models)).await));
        } else {
            reminders += u64::from(reported(Box::pin(fire_reminder(row.id, &types, &models)).await));
        }
    }
    Ok((reminders, escalations))
}

/// Whether a fire went out; a failure is reported and counts as not fired (the row's own
/// attempts and lease retry it).
fn reported(fired: Result<bool>) -> bool {
    fired.unwrap_or_else(|error| {
        laravel::report(error);
        false
    })
}

/// Frees rows whose worker died.
pub(crate) async fn expire_stale(now: Timestamp, config: &NotificationsConfig) -> Result<u64> {
    Ok(NotificationReminder::query()
        .filter(NotificationReminder::status.eq(ReminderStatus::Firing))
        .filter(NotificationReminder::claimed_at.lt(time::sub(now, &config.reminder_lease)))
        .update()
        .status(ReminderStatus::Pending)
        .claimed_at(None::<Timestamp>)
        .await?)
}

fn chain_rows(subject: &ModelRef, kind: &str, rule: &ReminderRule) -> Query {
    for_subject(subject, Some(kind))
        .filter(NotificationReminder::kind.eq(ReminderKind::Reminder))
        .filter(NotificationReminder::rule.eq(rule.rule_key()))
        .filter(NotificationReminder::recipient_type.is_not_null())
}

fn chain_key(subject: &ModelRef, kind: &str, rule: &str, recipient: &ModelRef) -> String {
    keys::reminder(
        &identity(subject),
        kind,
        rule,
        Some(&format!("to:{}", identity(recipient))),
    )
}

#[allow(clippy::too_many_arguments)] // One row of a chain.
async fn insert_chain(
    subject: &ModelRef,
    kind: &str,
    rule: &ReminderRule,
    recipient: &ModelRef,
    anchor_value: Timestamp,
    due: Timestamp,
    level: i64,
    snoozed_until: Option<Timestamp>,
) -> Result<Option<NotificationReminder>> {
    let mut row = NewRow::new(ReminderKind::Reminder, kind, subject, due);
    row.rule = Some(rule.rule_key());
    row.anchor = rule.anchor_attribute().map(str::to_owned);
    row.anchor_value = Some(anchor_value);
    row.level = level;
    row.recipients = Some(Recipients::user(recipient.clone()).to_stored()?);
    row.data = Some(json!({"reminder": rule.interval(), "occurrence": level}));
    row.active_key = Some(chain_key(subject, kind, &rule.rule_key(), recipient));
    row.recipient = Some(recipient.clone());
    row.snoozed_until = snoozed_until;
    let inserted = insert_row(row).await?;
    if let Some(row) = &inserted {
        ReminderScheduled { reminder: row.clone() }.dispatch().await?;
    }
    Ok(inserted)
}

/// The next row of a repeating chain.
async fn next(
    row: &NotificationReminder,
    rule: &ReminderRule,
    subject: &Host,
    now: Timestamp,
    level: i64,
) -> Result<Option<NotificationReminder>> {
    let Some(anchor_value) = row.anchor_value else {
        return Ok(None);
    };
    if rule.max_times().is_some_and(|max| level > max) {
        return Ok(None);
    }
    let after = if row.due_at > now { row.due_at } else { now };
    let due = match row.snoozed_until {
        None => next_due(rule, anchor_value, after),
        Some(snoozed) => next_snoozed(rule, snoozed, after),
    };
    let Some(due) = due else { return Ok(None) };
    if rule.end_for(subject).is_some_and(|end| due > end) {
        return Ok(None);
    }
    let Some(recipient) = row.recipient() else {
        return Ok(None);
    };
    if HostModels::current().await.load(&recipient).await?.is_none() {
        return Ok(None);
    }
    insert_chain(
        &subject.reference(),
        &row.notification_type,
        rule,
        &recipient,
        anchor_value,
        due,
        level,
        row.snoozed_until,
    )
    .await
}

/// Moves a chain row to a changed anchor.
async fn retime(
    row: &mut NotificationReminder,
    rule: &ReminderRule,
    subject: &Host,
    current: Option<Timestamp>,
    now: Timestamp,
) -> Result<u64> {
    let Some(current) = current else {
        cancel(row, CancelReason::AnchorCleared, ReminderStatus::Cancelled).await?;
        return Ok(1);
    };
    if same(Some(current), row.anchor_value) {
        return Ok(0);
    }
    let Some(due) = next_due(rule, current, minus_second(now)) else {
        return Ok(0);
    };
    if rule.end_for(subject).is_some_and(|end| due > end) {
        cancel(row, CancelReason::Passed, ReminderStatus::Cancelled).await?;
        return Ok(1);
    }
    if row.snoozed_until.is_some() {
        update!(row {
            snoozed_until: None::<Timestamp>
        })
        .await?;
    }
    reschedule(row, due, Some(current)).await?;
    Ok(1)
}

/// Starts a chain per recipient.
async fn start(
    subject: &Host,
    kind: &dyn NotificationType,
    rule: &ReminderRule,
    recipients: &[Host],
    now: Timestamp,
    restart: bool,
) -> Result<Vec<NotificationReminder>> {
    let anchor_value = match rule.anchor_attribute() {
        None => Some(now),
        Some(attribute) => anchor(subject, attribute),
    };
    let Some(anchor_value) = anchor_value else {
        return Ok(Vec::new());
    };
    let mut started = Vec::new();
    for recipient in recipients {
        if let Some(row) = start_for(subject, kind, rule, &recipient.reference(), anchor_value, now, restart).await? {
            started.push(row);
        }
    }
    Ok(started)
}

async fn start_for(
    subject: &Host,
    kind: &dyn NotificationType,
    rule: &ReminderRule,
    recipient: &ModelRef,
    anchor_value: Timestamp,
    now: Timestamp,
    restart: bool,
) -> Result<Option<NotificationReminder>> {
    let subject_ref = subject.reference();
    let rows = chain_rows(&subject_ref, kind.key(), rule)
        .filter(NotificationReminder::recipient_type.eq(recipient.kind.clone()))
        .filter(NotificationReminder::recipient_id.eq(key_of(recipient, "recipient")?))
        .lock_for_update()
        .get()
        .await?;
    if rows
        .iter()
        .any(|row| matches!(row.status, ReminderStatus::Pending | ReminderStatus::Firing))
    {
        return Ok(None);
    }
    if !rows.is_empty() && !restart {
        let latest = rows
            .iter()
            .map(|row| row.anchor_value.map_or(0, laravel::time::Timestamp::as_second))
            .max()
            .unwrap_or(0);
        if rule.anchor_attribute().is_none() || !rule.rearms() || anchor_value.as_second() <= latest {
            return Ok(None);
        }
    }
    let mut after = minus_second(now);
    for row in &rows {
        if row.status == ReminderStatus::Sent && same(row.anchor_value, Some(anchor_value)) && row.due_at > after {
            after = row.due_at;
        }
    }
    let Some(due) = next_due(rule, anchor_value, after) else {
        return Ok(None);
    };
    if rule.end_for(subject).is_some_and(|end| due > end) {
        return Ok(None);
    }
    insert_chain(&subject_ref, kind.key(), rule, recipient, anchor_value, due, 1, None).await
}

async fn resolve_recipients(
    kind: &dyn NotificationType,
    to: &Recipients,
    subject: &Host,
    models: &HostModels,
) -> Result<Vec<Host>> {
    normalise(
        to.resolve(Some(subject), models).await?,
        None,
        kind.notify_actor(),
        models,
    )
    .await
}

async fn known_recipients(
    subject: &ModelRef,
    kind: &str,
    rule: &ReminderRule,
    models: &HostModels,
) -> Result<Vec<Host>> {
    let mut seen = std::collections::HashSet::new();
    let mut recipients = Vec::new();
    for row in chain_rows(subject, kind, rule).get().await? {
        let Some(reference) = row.recipient() else { continue };
        if !seen.insert(identity(&reference)) {
            continue;
        }
        if let Some(loaded) = models.load_live(&reference).await? {
            recipients.push(loaded);
        }
    }
    Ok(recipients)
}

async fn sync_chain(
    subject: &Host,
    kind: &dyn NotificationType,
    rule: &ReminderRule,
    now: Timestamp,
    models: &HostModels,
) -> Result<u64> {
    let mut changed = 0;
    let subject_ref = subject.reference();
    if let Some(attribute) = rule.anchor_attribute() {
        let current = anchor(subject, attribute);
        let rows = chain_rows(&subject_ref, kind.key(), rule)
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .lock_for_update()
            .get()
            .await?;
        for mut row in rows {
            changed += retime(&mut row, rule, subject, current, now).await?;
        }
        if current.is_some() && rule.rearms() {
            let known = known_recipients(&subject_ref, kind.key(), rule, models).await?;
            changed += start(subject, kind, rule, &known, now, false).await?.len() as u64;
        }
    }
    if let Some(to) = rule.recipients() {
        let recipients = resolve_recipients(kind, to, subject, models).await?;
        changed += start(subject, kind, rule, &recipients, now, false).await?.len() as u64;
    }
    Ok(changed)
}

fn check_subject(kind: &dyn NotificationType, subject: &ModelRef, required: bool) -> Result<()> {
    match kind.subject() {
        Some(expected) if expected == subject.kind => Ok(()),
        None if !required => Ok(()),
        expected => Err(NotificationsError::InvalidSubject {
            kind: kind.key().to_owned(),
            expected: expected.unwrap_or("-").to_owned(),
            given: subject.kind.clone(),
        }),
    }
}

/// Schedules the type's rules for `subject` to `to` (PHP `ScheduleRemindersAction`).
pub(crate) async fn schedule(
    subject: &Host,
    kind: &str,
    to: &Recipients,
    restart: bool,
) -> Result<Vec<NotificationReminder>> {
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let definition = types.find(kind)?;
    let subject_ref = subject.reference();
    check_subject(definition.as_ref(), &subject_ref, true)?;
    let stored = to.to_stored()?;
    let now = crate::now();
    let mut rows = Vec::new();
    for rule in definition.reminders() {
        if rule.repeats() {
            let recipients = resolve_recipients(definition.as_ref(), to, subject, &models).await?;
            let (subject, definition, rule) = (Arc::clone(subject), Arc::clone(&definition), rule.clone());
            let chains = Box::pin(in_transaction(move || async move {
                start(&subject, definition.as_ref(), &rule, &recipients, now, restart).await
            }))
            .await?;
            rows.extend(chains);
            continue;
        }
        let Some(attribute) = rule.attribute() else { continue };
        let Some(anchor_value) = anchor(subject, attribute) else {
            continue;
        };
        for offset in rule.signed_offsets().into_iter().flatten() {
            let due = due_at(anchor_value, &offset);
            if due <= now {
                continue;
            }
            rows.push(
                upsert(
                    &subject_ref,
                    definition.key(),
                    &rule.rule_key(),
                    Some(attribute),
                    Some(&offset),
                    Some(anchor_value),
                    due,
                    Some(stored.clone()),
                    None,
                    true,
                )
                .await?,
            );
        }
    }
    Ok(rows)
}

/// An ad-hoc reminder (PHP `RemindAction`).
pub(crate) async fn remind(
    subject: &Host,
    kind: &str,
    rule: &ReminderRule,
    to: &Recipients,
    data: &Map<String, Value>,
) -> Result<Vec<NotificationReminder>> {
    let types = TypeRegistry::current().await;
    let definition = types.find(kind)?;
    let key = definition.key().to_owned();
    let subject_ref = subject.reference();
    check_subject(definition.as_ref(), &subject_ref, false)?;
    let invalid = |reason: &str| NotificationsError::InvalidReminder {
        kind: key.clone(),
        reason: reason.to_owned(),
    };
    if rule.repeats() {
        return Err(invalid(
            "repeating reminders are type rules — declare Reminder::every() on the type and schedule() it",
        ));
    }
    if !rule.escalation_rules().is_empty() || rule.has_condition() || rule.is_acknowledged_on_read() {
        return Err(invalid(
            "ad-hoc reminders take no condition, escalation or acknowledgedOnRead — declare them on a type rule",
        ));
    }
    if let Some(problem) = rule.problem() {
        return Err(problem);
    }
    let stored = to.to_stored()?;
    assert_data(data, &NotificationsConfig::current())?;
    let payload = Some(Value::Object(data.clone()));
    if rule.direction() == Direction::At {
        let at = rule
            .at_instant()
            .ok_or_else(|| invalid("Reminder::at() needs an instant"))?;
        let at = Timestamp::from_second(at.as_second()).unwrap_or(at);
        let rule_key = format!("adhoc:{}", rule.rule_key());
        return Ok(vec![
            upsert(
                &subject_ref,
                &key,
                &rule_key,
                None,
                None,
                None,
                at,
                Some(stored),
                payload,
                false,
            )
            .await?,
        ]);
    }
    let attribute = rule
        .attribute()
        .filter(|_| !rule.signed_offsets().is_empty())
        .ok_or_else(|| invalid("a relative reminder needs an attribute and an offset"))?;
    let anchor_value = anchor(subject, attribute).ok_or_else(|| invalid("the anchor attribute is empty"))?;
    let now = crate::now();
    let offsets = rule.signed_offsets();
    let mut rows = Vec::new();
    for offset in &offsets {
        let Some(offset) = offset else {
            return Err(invalid("every offset must be a positive ISO-8601 duration"));
        };
        let due = due_at(anchor_value, offset);
        if due <= now {
            continue;
        }
        let rule_key = format!(
            "adhoc:{}",
            if !rule.has_explicit_key() {
                format!("{attribute}:{offset}")
            } else if offsets.len() > 1 {
                format!("{}:{offset}", rule.rule_key())
            } else {
                rule.rule_key()
            }
        );
        rows.push(
            upsert(
                &subject_ref,
                &key,
                &rule_key,
                Some(attribute),
                Some(offset),
                Some(anchor_value),
                due,
                Some(stored.clone()),
                payload.clone(),
                false,
            )
            .await?,
        );
    }
    Ok(rows)
}

/// Re-reads the anchors of `subject` and moves its rows (PHP `SyncRemindersAction`).
pub(crate) async fn sync(subject: &Host, kind: Option<&str>) -> Result<u64> {
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let subject_ref = subject.reference();
    let definitions = if let Some(kind) = kind {
        vec![types.find(kind)?]
    } else {
        let mut definitions: Vec<_> = types
            .all()
            .into_iter()
            .filter(|kind| kind.subject() == Some(subject_ref.kind.as_str()))
            .collect();
        let ad_hoc = for_subject(&subject_ref, None)
            .filter(NotificationReminder::kind.eq(ReminderKind::Reminder))
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .filter(NotificationReminder::rule.like("adhoc:%"))
            .filter(NotificationReminder::anchor.is_not_null())
            .get()
            .await?;
        for row in ad_hoc {
            if !definitions.iter().any(|known| known.key() == row.notification_type)
                && let Some(kind) = types.get(&row.notification_type)
            {
                definitions.push(kind);
            }
        }
        definitions
    };
    let mut changed = 0;
    for definition in definitions {
        let (subject, models) = (Arc::clone(subject), models.clone());
        changed +=
            in_transaction(move || async move { sync_type(&subject, definition.as_ref(), &models).await }).await?;
    }
    Ok(changed)
}

async fn sync_type(subject: &Host, kind: &dyn NotificationType, models: &HostModels) -> Result<u64> {
    let now = crate::now();
    let subject_ref = subject.reference();
    let mut changed = 0;
    let active = for_subject(&subject_ref, Some(kind.key()))
        .filter(NotificationReminder::kind.eq(ReminderKind::Reminder))
        .filter(NotificationReminder::status.is_in([ReminderStatus::Pending, ReminderStatus::Firing]))
        .lock_for_update()
        .get()
        .await?;
    for rule in kind.reminders() {
        if rule.repeats() {
            changed += sync_chain(subject, kind, &rule, now, models).await?;
            continue;
        }
        let Some(attribute) = rule.attribute() else { continue };
        let current = anchor(subject, attribute);
        for offset in rule.signed_offsets().into_iter().flatten() {
            let rows: Vec<NotificationReminder> = active
                .iter()
                .filter(|row| {
                    row.rule.as_deref() == Some(rule.rule_key().as_str())
                        && row.offset.as_deref() == Some(offset.as_str())
                })
                .cloned()
                .collect();
            changed += sync_offset(&subject_ref, kind, &rule, &offset, current, rows, now).await?;
        }
    }
    for mut row in active {
        if !is_ad_hoc(row.rule.as_deref()) || row.status != ReminderStatus::Pending {
            continue;
        }
        let (Some(attribute), Some(offset)) = (row.anchor.clone(), row.offset.clone()) else {
            continue;
        };
        changed += retime_offset(&mut row, anchor(subject, &attribute), &offset, now).await?;
    }
    Ok(changed)
}

async fn sync_offset(
    subject: &ModelRef,
    kind: &dyn NotificationType,
    rule: &ReminderRule,
    offset: &str,
    current: Option<Timestamp>,
    rows: Vec<NotificationReminder>,
    now: Timestamp,
) -> Result<u64> {
    if rows.iter().any(|row| row.status == ReminderStatus::Firing) {
        return Ok(0);
    }
    if let Some(mut pending) = rows.into_iter().find(|row| row.status == ReminderStatus::Pending) {
        return retime_offset(&mut pending, current, offset, now).await;
    }
    let Some(current) = current else { return Ok(0) };
    if rule.recipients().is_none() {
        return Ok(0);
    }
    let due = due_at(current, offset);
    if due <= now {
        return Ok(0);
    }
    let terminal = for_subject(subject, Some(kind.key()))
        .filter(NotificationReminder::kind.eq(ReminderKind::Reminder))
        .filter(NotificationReminder::rule.eq(rule.rule_key()))
        .filter(NotificationReminder::offset.eq(offset.to_owned()))
        .filter(NotificationReminder::status.is_not_in([ReminderStatus::Pending, ReminderStatus::Firing]))
        .order_by(NotificationReminder::id.desc())
        .get()
        .await?;
    for row in &terminal {
        if same(row.anchor_value, Some(current))
            && !matches!(
                row.cancel_reason,
                Some(CancelReason::SubjectDeleted | CancelReason::AnchorCleared | CancelReason::Passed)
            )
        {
            return Ok(0);
        }
    }
    if terminal.iter().any(|row| row.status == ReminderStatus::Sent) && !rule.rearms() {
        return Ok(0);
    }
    let mut row = NewRow::new(ReminderKind::Reminder, kind.key(), subject, due);
    row.rule = Some(rule.rule_key());
    row.anchor = rule.attribute().map(str::to_owned);
    row.offset = Some(offset.to_owned());
    row.anchor_value = Some(current);
    row.active_key = Some(keys::reminder(
        &identity(subject),
        kind.key(),
        &rule.rule_key(),
        Some(offset),
    ));
    match insert_row(row).await? {
        Some(row) => {
            ReminderScheduled { reminder: row }.dispatch().await?;
            Ok(1)
        }
        None => Ok(0),
    }
}

async fn retime_offset(
    row: &mut NotificationReminder,
    current: Option<Timestamp>,
    offset: &str,
    now: Timestamp,
) -> Result<u64> {
    let Some(current) = current else {
        cancel(row, CancelReason::AnchorCleared, ReminderStatus::Cancelled).await?;
        return Ok(1);
    };
    let due = due_at(current, offset);
    if same(Some(due), Some(row.due_at)) {
        return Ok(0);
    }
    if due <= now {
        cancel(row, CancelReason::Passed, ReminderStatus::Cancelled).await?;
        return Ok(1);
    }
    reschedule(row, due, Some(current)).await?;
    Ok(1)
}

/// Snoozes the type's repeating chains of `recipient` until `until` (PHP `SnoozeRemindersAction`).
pub(crate) async fn snooze(subject: &Host, kind: &str, recipient: &ModelRef, until: Timestamp) -> Result<u64> {
    let types = TypeRegistry::current().await;
    let definition = types.find(kind)?;
    let until = Timestamp::from_second(until.as_second()).unwrap_or(until);
    if until <= crate::now() {
        return Err(NotificationsError::InvalidSnooze {
            kind: definition.key().to_owned(),
            reason: format!("until ({}) is not in the future", time::format_utc(until)),
        });
    }
    let rules: Vec<ReminderRule> = definition
        .reminders()
        .into_iter()
        .filter(ReminderRule::repeats)
        .collect();
    if rules.is_empty() {
        return Err(NotificationsError::InvalidSnooze {
            kind: definition.key().to_owned(),
            reason: "it has no repeating rule (Reminder::every())".into(),
        });
    }
    let (subject, recipient) = (Arc::clone(subject), recipient.clone());
    in_transaction(move || async move {
        let mut changed = 0;
        for rule in rules {
            changed += snooze_chain(&subject, definition.as_ref(), &rule, &recipient, until).await?;
        }
        Ok(changed)
    })
    .await
}

async fn snooze_chain(
    subject: &Host,
    kind: &dyn NotificationType,
    rule: &ReminderRule,
    recipient: &ModelRef,
    until: Timestamp,
) -> Result<u64> {
    let row = chain_rows(&subject.reference(), kind.key(), rule)
        .filter(NotificationReminder::recipient_type.eq(recipient.kind.clone()))
        .filter(NotificationReminder::recipient_id.eq(key_of(recipient, "recipient")?))
        .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
        .lock_for_update()
        .first()
        .await?;
    let Some(mut row) = row else { return Ok(0) };
    if same(Some(row.due_at), Some(until)) && same(row.snoozed_until, Some(until)) {
        return Ok(0);
    }
    if rule.end_for(subject).is_some_and(|end| until > end) {
        cancel(&mut row, CancelReason::Passed, ReminderStatus::Cancelled).await?;
        return Ok(1);
    }
    update!(row {
        snoozed_until: Some(until)
    })
    .await?;
    let anchor_value = row.anchor_value;
    reschedule(&mut row, until, anchor_value).await?;
    Ok(1)
}

/// Acknowledges `subject`'s fired rows and cancels their pending escalations and chains (PHP
/// `AcknowledgeAction`); the count cancelled.
pub(crate) async fn acknowledge(subject: &ModelRef, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64> {
    let (subject, kind, by) = (subject.clone(), kind.map(str::to_owned), by.cloned());
    in_transaction(move || async move {
        let now = crate::now();
        let scope = |query: Query| -> Result<Query> {
            Ok(match &by {
                None => query,
                Some(by) => {
                    let id = key_of(by, "acknowledger")?;
                    query.filter(db::any([
                        NotificationReminder::recipient_type.is_null(),
                        db::all([
                            NotificationReminder::recipient_type.eq(by.kind.clone()),
                            NotificationReminder::recipient_id.eq(id),
                        ]),
                    ]))
                }
            })
        };
        let (by_kind, by_id) = match &by {
            Some(by) => (Some(by.kind.clone()), Some(key_of(by, "acknowledger")?)),
            None => (None, None),
        };
        scope(for_subject(&subject, kind.as_deref()))?
            .filter(NotificationReminder::acknowledged_at.is_null())
            .filter(NotificationReminder::status.is_in([ReminderStatus::Firing, ReminderStatus::Sent]))
            .update()
            .acknowledged_at(Some(now))
            .acknowledger_type(by_kind)
            .acknowledger_id(by_id)
            .await?;
        let pending = scope(for_subject(&subject, kind.as_deref()))?
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .filter(db::any([
                NotificationReminder::kind.eq(ReminderKind::Escalation),
                NotificationReminder::recipient_type.is_not_null(),
            ]))
            .lock_for_update()
            .get()
            .await?;
        let count = pending.len() as u64;
        for mut row in pending {
            cancel(&mut row, CancelReason::Acknowledged, ReminderStatus::Cancelled).await?;
        }
        Ok(count)
    })
    .await
}

/// Reading items acknowledges reminders whose rule says so (PHP `ReadAcknowledgements`).
pub(crate) async fn acknowledge_read(reminder_ids: &[crate::NotificationId], reader: &Host) -> Result<()> {
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    for id in reminder_ids {
        let Some(reminder) = NotificationReminder::query().find(*id).await? else {
            continue;
        };
        let Some(kind) = types.get(&reminder.notification_type) else {
            continue;
        };
        let root = match reminder.parent_id {
            None => Some(reminder.clone()),
            Some(parent) => NotificationReminder::query().find(parent).await?,
        };
        let rule = root
            .as_ref()
            .and_then(|root| rule_of(kind.as_ref(), root.rule.as_deref()));
        if !rule.is_some_and(|rule| rule.is_acknowledged_on_read()) {
            continue;
        }
        let subject = subject_present(kind.as_ref(), &reminder, &models).await?;
        if let Some(subject) = subject
            && allows(kind.as_ref(), reader, Some(&subject), true).await?
        {
            acknowledge(
                &subject.reference(),
                Some(&reminder.notification_type),
                Some(&reader.reference()),
            )
            .await?;
        }
    }
    Ok(())
}

/// Syncs every subject of a type (PHP `BackfillRemindersAction`); the count of subjects.
pub(crate) async fn backfill(kind: &str, subjects: Vec<Host>) -> Result<u64> {
    let types = TypeRegistry::current().await;
    let definition = types.find(kind)?;
    if definition.subject().is_none() || definition.reminders().is_empty() {
        return Err(NotificationsError::InvalidReminder {
            kind: kind.to_owned(),
            reason: "the type declares no reminders".into(),
        });
    }
    let mut count = 0;
    for subject in subjects {
        // PHP's `$class::query()` leaves soft-deleted subjects out of the walk.
        if crate::host::is_trashed(&subject) {
            continue;
        }
        sync(&subject, Some(definition.key())).await?;
        count += 1;
    }
    Ok(count)
}
