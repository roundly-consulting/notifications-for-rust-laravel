//! The JSON the HTTP API returns (PHP `InboxItemResource`, `InboxCountsResource`, `TypeResource`,
//! `PreferencesResource`). Host models render through the toolkit's reference renderer
//! (`{id, type}` with the morph name, never a type path); a host swaps it in `with_services`.

use package_toolkit_for_rust_laravel::reference;
use serde_json::{Map, Value, json};

use crate::NAMESPACE;
use crate::enums::Channel;
use crate::error::Result;
use crate::host::{ContextReference, Host, HostModels};
use crate::inbox::InboxCounts;
use crate::models::InboxItem;
use crate::preferences::PreferencesOverview;
use crate::time::iso8601;
use crate::types::{CategoryDefinition, NotificationPayload, TypeDefinition, TypeRegistry};

/// The reference role of an inbox item's actor.
pub const ACTOR_ROLE: &str = "notifications.actor";
/// The reference role of an inbox item's subject.
pub const SUBJECT_ROLE: &str = "notifications.subject";

/// An inbox item, rendered for `viewer` (the item's recipient when `None`).
///
/// # Errors
///
/// Fails on a database or renderer error.
pub async fn inbox_item(item: &InboxItem, viewer: Option<&Host>) -> Result<Value> {
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let kind = types.get(&item.kind);
    let (data, escalated, reminder) = crate::sending::split_stored(&item.data);
    // PHP's morphTo relations leave soft-deleted models out: a trashed subject or actor is null.
    let present = |model: Option<Host>| model.filter(|model| !crate::host::is_trashed(model));
    let subject = present(
        models
            .load_columns(item.subject_type.as_deref(), item.subject_id)
            .await?,
    );
    let actor = present(models.load_columns(item.actor_type.as_deref(), item.actor_id).await?);
    let recipient = match viewer {
        Some(viewer) => Some(std::sync::Arc::clone(viewer)),
        None => {
            models
                .load_columns(Some(&item.recipient_type), Some(item.recipient_id))
                .await?
        }
    };
    let (title, body, url) = match (&kind, recipient) {
        (Some(kind), Some(recipient)) => {
            let payload = NotificationPayload {
                kind: item.kind.clone(),
                recipient,
                subject: subject.clone(),
                subject_key: item.subject_id,
                actor: actor.clone(),
                context: item.context_reference(),
                data: data.clone(),
                count: item.count,
                first_at: item.first_event_at,
                last_at: item.last_event_at,
                channel: Channel::Inbox,
                escalated,
                reminder,
            };
            (
                kind.title(&payload),
                kind.body(&payload),
                crate::mail::safe_url(kind.url(&payload).as_deref()),
            )
        }
        _ => (item.title.clone(), None, item.url.clone()),
    };
    let actor = match &actor {
        Some(actor) => reference::render_one(ACTOR_ROLE, &actor.reference()).await?,
        None => Value::Null,
    };
    let subject = match &subject {
        Some(subject) => reference::render_one(SUBJECT_ROLE, &subject.reference()).await?,
        None => Value::Null,
    };
    // Fail closed: without the type, nothing says which data is public.
    let data = kind.as_ref().map_or_else(Map::new, |kind| kind.public_data(data));
    Ok(json!({
        "id": item.id,
        "type": item.kind,
        "category": item.category,
        "title": title,
        "body": body,
        "url": url,
        "count": item.count,
        "data": data,
        "actor": actor,
        "subject": subject,
        "context": item.context_reference().as_ref().map_or(Value::Null, context),
        "priority": {"value": item.priority.as_str(), "label": item.priority.label()},
        "read_at": item.read_at.map(iso8601),
        "archived_at": item.archived_at.map(iso8601),
        "first_event_at": iso8601(item.first_event_at),
        "last_event_at": iso8601(item.last_event_at),
    }))
}

/// A context: `{key, label}`, plus `{id, type}` (the morph name) for a model context.
#[must_use]
pub fn context(reference: &ContextReference) -> Value {
    let mut output = Map::new();
    output.insert("key".into(), json!(reference.key));
    output.insert("label".into(), json!(reference.label));
    if let Some(kind) = &reference.kind {
        output.insert("id".into(), json!(reference.id));
        output.insert("type".into(), json!(kind));
    }
    Value::Object(output)
}

/// The counts.
#[must_use]
pub fn counts(counts: &InboxCounts) -> Value {
    json!({
        "unread": counts.unread,
        "total": counts.total,
        "contexts": counts.contexts.iter().map(|context| json!({
            "key": context.key,
            "label": context.label,
            "unread": context.unread_count,
        })).collect::<Vec<_>>(),
    })
}

/// A type.
#[must_use]
pub fn kind(definition: &TypeDefinition) -> Value {
    json!({
        "key": definition.key,
        "category": {"key": definition.category, "label": CategoryDefinition::of(&definition.category).label},
        "label": definition.label,
        "description": definition.description,
        "channels": definition.channels.iter().map(|channel| json!({
            "value": channel.as_str(),
            "label": channel.label(),
            "default": definition.default_channels.contains(channel),
        })).collect::<Vec<_>>(),
        "mandatory": definition.mandatory,
        "priority": {"value": definition.priority.as_str(), "label": definition.priority.label()},
        "digestible": definition.digestible,
    })
}

/// The preferences screen.
#[must_use]
pub fn preferences(overview: &PreferencesOverview) -> Value {
    let reason = |mandatory: bool| {
        let line = if mandatory { "locked_mandatory" } else { "locked_inbox" };
        package_toolkit_for_rust_laravel::translation::trans(&format!("{NAMESPACE}::preferences.{line}"))
    };
    json!({
        "types": overview.rows.iter().map(|row| json!({
            "type": kind(&row.kind),
            "channels": row.channels.iter().map(|channel| json!({
                "channel": channel.channel.as_str(),
                "label": channel.channel.label(),
                "enabled": channel.enabled,
                "default": channel.default,
                "locked": channel.locked,
                "locked_reason": if channel.locked { Value::String(reason(row.kind.mandatory)) } else { Value::Null },
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "digest": {
            "frequency": {"value": overview.digest.frequency.as_str(), "label": overview.digest.frequency.label()},
            "time": overview.digest.time,
        },
        "quiet_hours": overview.quiet_hours.as_ref().map(|quiet| json!({"start": quiet.start, "end": quiet.end})),
        "timezone": overview.timezone,
    })
}
