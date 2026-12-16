//! The inbox: one recipient's items, filtered and paged, and its mutations (PHP `InboxQueries`,
//! `InboxHandle` reads and the `Inbox/*` actions).

use laravel::db::{self, Builder, col};
use laravel::pagination::Paginator;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde::Serialize;

use crate::config::NotificationsConfig;
use crate::enums::{CancelReason, DeliveryStatus};
use crate::error::{NotificationsError, Result};
use crate::events::{InboxItemArchived, InboxItemUnarchived, InboxItemsRead};
use crate::host::{Context, Host, HostModels, identity};
use crate::key_types::user_key;
use crate::models::{InboxItem, NotificationDelivery};
use crate::sending::{allows, key_of, present, subject_key_of};
use crate::types::TypeRegistry;

/// Which items a listing shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxStatus {
    /// Not archived (the default).
    #[default]
    Active,
    /// Unread and not archived.
    Unread,
    /// Read and not archived.
    Read,
    /// Archived.
    Archived,
    /// Everything.
    All,
}

impl InboxStatus {
    /// From the HTTP `status` value.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "unread" => Self::Unread,
            "read" => Self::Read,
            "archived" => Self::Archived,
            "all" => Self::All,
            _ => return None,
        })
    }
}

/// A listing's filters (PHP `InboxHandle`'s state).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct InboxFilter {
    /// Which items.
    pub status: InboxStatus,
    /// Only this context key.
    pub context: Option<String>,
    /// Only items without a context.
    pub without_context: bool,
    /// Only this category.
    pub category: Option<String>,
    /// Only this type.
    pub kind: Option<String>,
    /// Only items with an event since.
    pub since: Option<Timestamp>,
}

impl InboxFilter {
    /// The filter key of a context (`company:3` for a model, the key itself otherwise).
    #[must_use]
    pub fn context_key(context: &Context) -> String {
        match context {
            Context::Key { key, .. } => key.clone(),
            Context::Model { model, .. } => identity(model),
        }
    }
}

/// One context's unread count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContextCount {
    /// The key.
    pub key: String,
    /// The latest label.
    pub label: String,
    /// Unread items.
    pub unread_count: i64,
}

/// A cursor page of an inbox, newest first (PHP `cursorPaginate`). Serializes like a Laravel
/// cursor paginator: `data`, `per_page`, `next_cursor`, `prev_cursor`.
#[derive(Clone, Debug, Serialize)]
pub struct InboxCursorPage {
    /// The items (re-checked when `NOTIFICATIONS_INBOX_RECHECK` is on, so a page may hold fewer).
    #[serde(rename = "data")]
    pub items: Vec<InboxItem>,
    /// The page size asked for.
    pub per_page: u64,
    /// The cursor of the next (older) page, `None` on the last one.
    pub next_cursor: Option<String>,
    /// The cursor of the previous (newer) page, `None` on the first one.
    #[serde(rename = "prev_cursor")]
    pub previous_cursor: Option<String>,
}

/// The inbox counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InboxCounts {
    /// Unread, not archived.
    pub unread: i64,
    /// Not archived.
    pub total: i64,
    /// Per context.
    pub contexts: Vec<ContextCount>,
}

/// The live items of `recipient`.
pub(crate) fn of(recipient: &ModelRef) -> Builder<InboxItem> {
    InboxItem::live()
        .filter(InboxItem::recipient_type.eq(recipient.kind.clone()))
        .filter(InboxItem::recipient_id.eq(user_key(&recipient.id).unwrap_or_else(crate::HostModelKey::unmatched)))
}

fn filtered(mut query: Builder<InboxItem>, filter: &InboxFilter) -> Builder<InboxItem> {
    query = match filter.status {
        InboxStatus::Unread => query
            .filter(InboxItem::archived_at.is_null())
            .filter(InboxItem::read_at.is_null()),
        InboxStatus::Read => query
            .filter(InboxItem::archived_at.is_null())
            .filter(InboxItem::read_at.is_not_null()),
        InboxStatus::Archived => query.filter(InboxItem::archived_at.is_not_null()),
        InboxStatus::All => query,
        InboxStatus::Active => query.filter(InboxItem::archived_at.is_null()),
    };
    if let Some(context) = &filter.context {
        query = query.filter(InboxItem::context_key.eq(context.clone()));
    } else if filter.without_context {
        query = query.filter(InboxItem::context_key.is_null());
    }
    if let Some(category) = &filter.category {
        query = query.filter(InboxItem::category.eq(category.clone()));
    }
    if let Some(kind) = &filter.kind {
        query = query.filter(InboxItem::kind.eq(kind.clone()));
    }
    if let Some(since) = filter.since {
        query = query.filter(InboxItem::last_event_at.ge(since));
    }
    query
}

fn listing(recipient: &ModelRef, filter: &InboxFilter) -> Builder<InboxItem> {
    filtered(of(recipient), filter)
        .order_by(InboxItem::last_event_at.desc())
        .order_by(InboxItem::id.desc())
}

/// Whether the recipient may still see the item (`NOTIFICATIONS_INBOX_RECHECK`).
async fn visible(item: &InboxItem, recipient: &Host, types: &TypeRegistry, models: &HostModels) -> Result<bool> {
    let Some(kind) = types.get(&item.kind) else {
        return Ok(true);
    };
    let Some(subject) = item.subject() else { return Ok(true) };
    let subject = present(kind.as_ref(), models.load(&subject).await?);
    allows(kind.as_ref(), recipient, subject.as_ref(), true).await
}

async fn recheck(items: Vec<InboxItem>, recipient: &Host) -> Result<Vec<InboxItem>> {
    if !NotificationsConfig::current().recheck_on_read {
        return Ok(items);
    }
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let mut kept = Vec::with_capacity(items.len());
    for item in items {
        if visible(&item, recipient, &types, &models).await? {
            kept.push(item);
        }
    }
    Ok(kept)
}

/// The page size: requested, else the default, clamped to `[1, max_per_page]`.
pub(crate) fn per_page(requested: Option<i64>) -> u64 {
    let config = NotificationsConfig::current();
    let size = requested
        .unwrap_or_else(|| config.per_page())
        .clamp(1, config.max_per_page.get());
    u64::try_from(size).unwrap_or(1)
}

/// A page of items.
pub(crate) async fn paginate(
    recipient: &Host,
    filter: &InboxFilter,
    per_page: u64,
    page: Option<u64>,
) -> Result<Paginator<InboxItem>> {
    let paginator = listing(&recipient.reference(), filter)
        .paginate(per_page)
        .page(page)
        .await?;
    let total = paginator.total();
    let current = paginator.current_page();
    let items = recheck(paginator.into_items(), recipient).await?;
    Ok(Paginator::new(items, total, per_page, current))
}

/// A cursor page after (or before) `cursor`; `None` starts at the newest item.
pub(crate) async fn cursor_paginate(
    recipient: &Host,
    filter: &InboxFilter,
    per_page: u64,
    cursor: Option<String>,
) -> Result<InboxCursorPage> {
    // A missing cursor is the first page, never the request's `?cursor=` (the handle is not HTTP).
    let paginator = listing(&recipient.reference(), filter)
        .cursor_paginate(per_page)
        .cursor(Some(cursor.unwrap_or_default()))
        .await?;
    let next_cursor = paginator.next_cursor();
    let previous_cursor = paginator.previous_cursor();
    let items = recheck(paginator.into_items(), recipient).await?;
    Ok(InboxCursorPage {
        items,
        per_page,
        next_cursor,
        previous_cursor,
    })
}

/// Up to `limit` items.
pub(crate) async fn get(recipient: &Host, filter: &InboxFilter, limit: Option<u64>) -> Result<Vec<InboxItem>> {
    let limit =
        limit.unwrap_or_else(|| u64::try_from(NotificationsConfig::current().max_per_page.get()).unwrap_or(100));
    let items = listing(&recipient.reference(), filter).limit(limit).get().await?;
    recheck(items, recipient).await
}

/// One item of `recipient`, or [`NotificationsError::InboxItemNotFound`].
pub(crate) async fn find(recipient: &ModelRef, id: crate::NotificationId) -> Result<InboxItem> {
    of(recipient)
        .filter(InboxItem::id.eq(id))
        .first()
        .await?
        .ok_or(NotificationsError::InboxItemNotFound)
}

/// One visible item.
pub(crate) async fn find_visible(recipient: &Host, id: crate::NotificationId) -> Result<InboxItem> {
    let item = find(&recipient.reference(), id).await?;
    if NotificationsConfig::current().recheck_on_read {
        let types = TypeRegistry::current().await;
        let models = HostModels::current().await;
        if !visible(&item, recipient, &types, &models).await? {
            return Err(NotificationsError::InboxItemNotFound);
        }
    }
    Ok(item)
}

/// Unread items matching the filter's context, category, type and since.
pub(crate) async fn unread_count(recipient: &ModelRef, filter: &InboxFilter) -> Result<i64> {
    let filter = InboxFilter {
        status: InboxStatus::Unread,
        ..filter.clone()
    };
    Ok(i64::try_from(filtered(of(recipient), &filter).count().await?).unwrap_or(i64::MAX))
}

/// The counts: unread, total and unread per context with the latest label.
pub(crate) async fn counts(recipient: &ModelRef) -> Result<InboxCounts> {
    let base = || of(recipient).filter(InboxItem::archived_at.is_null());
    let unread = i64::try_from(base().filter(InboxItem::read_at.is_null()).count().await?).unwrap_or(i64::MAX);
    let total = i64::try_from(base().count().await?).unwrap_or(i64::MAX);
    // Grouped in the database, one label read per context (PHP `selectRaw … groupBy` and
    // `labels()`): a polled endpoint never loads the inbox's history.
    let Some(recipient_id) = user_key(&recipient.id) else {
        return Ok(InboxCounts {
            unread,
            total,
            contexts: Vec::new(),
        });
    };
    let table = || {
        db::table("notification_inbox_items")
            .filter(col("recipient_type").eq(recipient.kind.clone()))
            .filter(col("recipient_id").eq(recipient_id))
            .filter(col("deleted_at").is_null())
    };
    let groups: Vec<(String, i64)> = table()
        .filter(col("archived_at").is_null())
        .filter(col("read_at").is_null())
        .filter(col("context_key").is_not_null())
        .select((col("context_key"), col("*").count().alias("unread_count")))
        .group_by(["context_key"])
        .order_by(col("context_key"))
        .get()
        .await?;
    let mut contexts = Vec::with_capacity(groups.len());
    for (key, unread_count) in groups {
        let label: Option<Option<String>> = table()
            .filter(col("context_key").eq(key.clone()))
            .order_by(col("last_event_at").desc())
            .order_by(col("id").desc())
            .value::<Option<String>>(col("context_label"))
            .await?;
        contexts.push(ContextCount {
            label: label.flatten().unwrap_or_else(|| key.clone()),
            key,
            unread_count,
        });
    }
    Ok(InboxCounts {
        unread,
        total,
        contexts,
    })
}

/// Marks one item read.
pub(crate) async fn mark_read(recipient: &Host, id: crate::NotificationId) -> Result<InboxItem> {
    let mut item = find(&recipient.reference(), id).await?;
    if item.read_at.is_none() {
        let now = crate::now();
        laravel::model::update!(item { read_at: Some(now) }).await?;
        InboxItemsRead {
            recipient: recipient.reference(),
            ids: vec![item.id],
        }
        .dispatch()
        .await?;
        if let Some(reminder) = item.reminder_id {
            crate::remind::acknowledge_read(&[reminder], recipient).await?;
        }
    }
    Ok(item)
}

/// Marks one item unread.
pub(crate) async fn mark_unread(recipient: &ModelRef, id: crate::NotificationId) -> Result<InboxItem> {
    let mut item = find(recipient, id).await?;
    if item.read_at.is_some() {
        laravel::model::update!(item {
            read_at: None::<Timestamp>
        })
        .await?;
    }
    Ok(item)
}

/// Marks every unread, unarchived item matching the filter read; the count marked.
pub(crate) async fn mark_all_read(recipient: &Host, filter: &InboxFilter) -> Result<u64> {
    let reference = recipient.reference();
    let mut scoped = InboxFilter {
        status: InboxStatus::Unread,
        ..filter.clone()
    };
    if scoped.context.is_some() {
        scoped.without_context = false;
    }
    let items = filtered(of(&reference), &scoped).get().await?;
    if items.is_empty() {
        return Ok(0);
    }
    let ids: Vec<crate::NotificationId> = items.iter().map(|item| item.id).collect();
    let marked = of(&reference)
        .filter(InboxItem::id.is_in(ids.clone()))
        .filter(InboxItem::read_at.is_null())
        .update()
        .read_at(Some(crate::now()))
        .await?;
    InboxItemsRead {
        recipient: reference,
        ids,
    }
    .dispatch()
    .await?;
    let reminders: Vec<crate::NotificationId> = items.iter().filter_map(|item| item.reminder_id).collect();
    crate::remind::acknowledge_read(&reminders, recipient).await?;
    Ok(marked)
}

/// Archives one item.
pub(crate) async fn archive(recipient: &ModelRef, id: crate::NotificationId) -> Result<InboxItem> {
    let mut item = find(recipient, id).await?;
    if item.archived_at.is_none() {
        laravel::model::update!(item {
            archived_at: Some(crate::now()),
            open_key: None::<String>
        })
        .await?;
        InboxItemArchived { item: item.clone() }.dispatch().await?;
    }
    Ok(item)
}

/// Unarchives one item.
pub(crate) async fn unarchive(recipient: &ModelRef, id: crate::NotificationId) -> Result<InboxItem> {
    let mut item = find(recipient, id).await?;
    if item.archived_at.is_some() {
        laravel::model::update!(item {
            archived_at: None::<Timestamp>
        })
        .await?;
        InboxItemUnarchived { item: item.clone() }.dispatch().await?;
    }
    Ok(item)
}

/// Soft deletes one item.
pub(crate) async fn delete(recipient: &ModelRef, id: crate::NotificationId) -> Result<()> {
    let mut item = find(recipient, id).await?;
    laravel::model::update!(item {
        open_key: None::<String>,
        deleted_at: Some(crate::now())
    })
    .await?;
    Ok(())
}

/// Removes a subject's items for everyone or one recipient, cancels its unsent mail and (for
/// everyone) its pending reminders; the count removed (PHP `RevokeNotificationsAction`).
pub(crate) async fn revoke(subject: &ModelRef, recipient: Option<&ModelRef>) -> Result<u64> {
    let subject_id = subject_key_of(subject)?;
    let recipient_key = match recipient {
        Some(recipient) => Some((recipient.kind.clone(), key_of(recipient, "recipient")?)),
        None => None,
    };
    let subject = subject.clone();
    laravel::db::transaction(async move |_| {
        let mut items = InboxItem::live()
            .filter(InboxItem::subject_type.eq(subject.kind.clone()))
            .filter(InboxItem::subject_id.eq(subject_id));
        let mut deliveries = NotificationDelivery::live()
            .filter(NotificationDelivery::subject_type.eq(subject.kind.clone()))
            .filter(NotificationDelivery::subject_id.eq(subject_id))
            .filter(NotificationDelivery::status.is_in([
                DeliveryStatus::Pending,
                DeliveryStatus::Held,
                DeliveryStatus::Digest,
            ]))
            .filter(NotificationDelivery::digest_run_id.is_null());
        if let Some((kind, id)) = &recipient_key {
            items = items
                .filter(InboxItem::recipient_type.eq(kind.clone()))
                .filter(InboxItem::recipient_id.eq(*id));
            deliveries = deliveries
                .filter(NotificationDelivery::recipient_type.eq(kind.clone()))
                .filter(NotificationDelivery::recipient_id.eq(*id));
        }
        let mut removed = items
            .update()
            .open_key(None::<String>)
            .deleted_at(Some(crate::now()))
            .await?;
        removed += deliveries
            .update()
            .status(DeliveryStatus::Cancelled)
            .cancel_reason(Some(CancelReason::Revoked))
            .open_key(None::<String>)
            .await?;
        if recipient_key.is_none() {
            removed += crate::remind::cancel_pending(&subject, None, CancelReason::Revoked, None)
                .await
                .map_err(laravel::Error::from)?;
        }
        Ok(removed)
    })
    .await
    .map_err(NotificationsError::from)
}

/// Archives or deletes a deleted subject's items; the count (PHP `ForgetSubjectInboxAction`).
pub(crate) async fn forget_subject(subject: &ModelRef, mode: &str) -> Result<u64> {
    let subject_id = subject_key_of(subject)?;
    let items = || {
        InboxItem::live()
            .filter(InboxItem::subject_type.eq(subject.kind.clone()))
            .filter(InboxItem::subject_id.eq(subject_id))
    };
    let count = items().count().await?;
    let now = crate::now();
    if mode == "archive" {
        items()
            .filter(InboxItem::archived_at.is_null())
            .update()
            .archived_at(Some(now))
            .await?;
        items().update().open_key(None::<String>).await?;
    } else {
        items().update().open_key(None::<String>).deleted_at(Some(now)).await?;
    }
    Ok(count)
}
