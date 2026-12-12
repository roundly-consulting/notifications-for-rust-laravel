//! The sweep and the prune (PHP `SweepAction`, `PruneNotificationsAction`).

use crate::config::NotificationsConfig;
use crate::data::{PruneReport, SweepReport};
use crate::enums::{DeliveryStatus, DigestRunStatus, ReminderKind, ReminderStatus};
use crate::error::Result;
use crate::models::{DigestRun, InboxItem, NotificationDelivery, NotificationReceipt, NotificationReminder};
use crate::time;

const CHUNK: u64 = 500;

/// Runs the sweep's parts (all of them, or `only`).
pub(crate) async fn sweep(only: Option<&[String]>) -> Result<SweepReport> {
    let runs = |part: &str| only.is_none_or(|only| only.iter().any(|known| known == part));
    let expired = if runs("claims") {
        crate::delivery::expire_stale_claims().await?
    } else {
        0
    };
    let deliveries = if runs("deliveries") {
        crate::delivery::dispatch_due().await?
    } else {
        0
    };
    let digests = if runs("digests") {
        crate::digests::send_due().await?
    } else {
        0
    };
    let (reminders, escalations) = match (runs("reminders"), runs("escalations")) {
        (true, true) => Box::pin(crate::remind::fire_due(None)).await?,
        (true, false) => Box::pin(crate::remind::fire_due(Some(ReminderKind::Reminder))).await?,
        (false, true) => Box::pin(crate::remind::fire_due(Some(ReminderKind::Escalation))).await?,
        (false, false) => (0, 0),
    };
    Ok(SweepReport {
        deliveries,
        digests,
        reminders,
        escalations,
        expired,
    })
}

/// Fails when a chunk names the keys the one before did: its delete removed none of them, so the
/// loop would read them again forever. Laravel Rust binds a ULID upper case, so a delete by key
/// misses rows stored in lower case (PHP's `HasUlids`).
fn moved(table: &str, previous: &[crate::NotificationId], ids: &[crate::NotificationId]) -> Result<()> {
    let sorted = |keys: &[crate::NotificationId]| {
        let mut keys = keys.to_vec();
        keys.sort_unstable();
        keys
    };
    match ids.first() {
        Some(first) if previous.len() == ids.len() && sorted(previous) == sorted(ids) => {
            Err(laravel::Error::msg(format!(
                "Pruning [{table}] stopped: the keys did not move past [{first}]. ULID keys must be stored upper case."
            ))
            .into())
        }
        _ => Ok(()),
    }
}

/// Deletes old rows in chunks; the counts.
// One block per table, as PHP's `PruneNotificationsAction`.
#[allow(clippy::too_many_lines)]
pub(crate) async fn prune() -> Result<PruneReport> {
    let config = NotificationsConfig::current();
    let now = crate::now();
    let mut report = PruneReport::default();

    let before = time::sub(now, &config.prune_inbox_after);
    let mut previous = Vec::new();
    loop {
        let ids = InboxItem::query()
            .filter(laravel::db::any([
                laravel::db::all([InboxItem::read_at.is_not_null(), InboxItem::archived_at.is_not_null()]),
                InboxItem::deleted_at.is_not_null(),
            ]))
            .filter(InboxItem::last_event_at.lt(before))
            .limit(CHUNK)
            .pluck(InboxItem::id)
            .await?;
        if ids.is_empty() {
            break;
        }
        moved("notification_inbox_items", &previous, &ids)?;
        previous.clone_from(&ids);
        let size = ids.len() as u64;
        report.inbox_items += InboxItem::query().filter(InboxItem::id.is_in(ids)).delete().await?;
        if size < CHUNK {
            break;
        }
    }

    let before = time::sub(now, &config.prune_deliveries_after);
    let mut previous = Vec::new();
    loop {
        let ids = NotificationDelivery::query()
            .filter(NotificationDelivery::status.is_in([
                DeliveryStatus::Sent,
                DeliveryStatus::Cancelled,
                DeliveryStatus::Failed,
                DeliveryStatus::Undeliverable,
            ]))
            .filter(NotificationDelivery::updated_at.lt(before))
            .limit(CHUNK)
            .pluck(NotificationDelivery::id)
            .await?;
        if ids.is_empty() {
            break;
        }
        moved("notification_deliveries", &previous, &ids)?;
        previous.clone_from(&ids);
        let size = ids.len() as u64;
        report.deliveries += NotificationDelivery::query()
            .filter(NotificationDelivery::id.is_in(ids))
            .delete()
            .await?;
        if size < CHUNK {
            break;
        }
    }

    let before = time::sub(now, &config.prune_digest_runs_after);
    let candidates = DigestRun::query()
        .filter(DigestRun::status.is_in([DigestRunStatus::Sent, DigestRunStatus::Empty, DigestRunStatus::Failed]))
        .filter(DigestRun::updated_at.lt(before))
        .pluck(DigestRun::id)
        .await?;
    for chunk in candidates.chunks(500) {
        let busy: Vec<Option<crate::NotificationId>> = NotificationDelivery::query()
            .filter(NotificationDelivery::digest_run_id.is_in(chunk.to_vec()))
            .filter(NotificationDelivery::status.is_in([
                DeliveryStatus::Digest,
                DeliveryStatus::Pending,
                DeliveryStatus::Held,
                DeliveryStatus::Sending,
            ]))
            .pluck(NotificationDelivery::digest_run_id)
            .await?;
        let ids: Vec<crate::NotificationId> = chunk.iter().copied().filter(|id| !busy.contains(&Some(*id))).collect();
        if !ids.is_empty() {
            report.digest_runs += DigestRun::query().filter(DigestRun::id.is_in(ids)).delete().await?;
        }
    }

    let before = time::sub(now, &config.prune_reminders_after);
    let candidates = NotificationReminder::query()
        .filter(NotificationReminder::status.is_in([
            ReminderStatus::Sent,
            ReminderStatus::Cancelled,
            ReminderStatus::Skipped,
        ]))
        .filter(NotificationReminder::updated_at.lt(before))
        .pluck(NotificationReminder::id)
        .await?;
    for chunk in candidates.chunks(500) {
        let busy: Vec<Option<crate::NotificationId>> = NotificationReminder::query()
            .filter(NotificationReminder::parent_id.is_in(chunk.to_vec()))
            .filter(NotificationReminder::status.is_in([ReminderStatus::Pending, ReminderStatus::Firing]))
            .pluck(NotificationReminder::parent_id)
            .await?;
        let ids: Vec<crate::NotificationId> = chunk.iter().copied().filter(|id| !busy.contains(&Some(*id))).collect();
        if !ids.is_empty() {
            report.reminders += NotificationReminder::query()
                .filter(NotificationReminder::id.is_in(ids))
                .delete()
                .await?;
        }
    }

    let before = time::sub(now, &config.idempotency_ttl);
    let mut previous = Vec::new();
    loop {
        let ids = NotificationReceipt::query()
            .filter(NotificationReceipt::created_at.lt(before))
            .limit(CHUNK)
            .pluck(NotificationReceipt::id)
            .await?;
        if ids.is_empty() {
            break;
        }
        moved("notification_receipts", &previous, &ids)?;
        previous.clone_from(&ids);
        let size = ids.len() as u64;
        report.receipts += NotificationReceipt::query()
            .filter(NotificationReceipt::id.is_in(ids))
            .delete()
            .await?;
        if size < CHUNK {
            break;
        }
    }
    Ok(report)
}
