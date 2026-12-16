//! Digests: parked low-priority mail grouped into one mail per recipient and period (PHP
//! `SendDueDigestsAction`, `SendDigestAction`, `PreviewDigestAction`, `DigestRuns`).

use std::collections::BTreeSet;
use std::sync::Arc;

use laravel::db::{self, col};
use laravel::model::create;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::config::NotificationsConfig;
use crate::enums::{CancelReason, Channel, DeliveryStatus, DigestFrequency, DigestRunStatus};
use crate::error::{NotificationsError, Result};
use crate::events::{DigestSent, NotificationMailSuppressed};
use crate::host::{Host, HostModels};
use crate::jobs::{SendDigestJob, queue};
use crate::mail::{self, DigestLine, NotificationMail};
use crate::models::{DigestRun, NotificationDelivery};
use crate::sending::{allows, digest_slot, present};
use crate::types::{CategoryDefinition, NotificationType, TypeRegistry};
use crate::{delivery, preferences, time};

/// One entry of a digest.
struct Entry {
    delivery: NotificationDelivery,
    kind: Arc<dyn NotificationType>,
    subject: Option<Host>,
}

/// Whether a parked delivery still belongs in the digest, or why not (PHP `DigestEntries`).
async fn entry(
    delivery: NotificationDelivery,
    recipient: &Host,
    types: &TypeRegistry,
    models: &HostModels,
) -> Result<std::result::Result<Entry, CancelReason>> {
    let config = NotificationsConfig::current();
    let Some(kind) = types.get(&delivery.kind) else {
        return Ok(Err(CancelReason::UnknownType));
    };
    let subject_given = delivery.subject_type.is_some();
    let subject = match delivery.subject() {
        Some(subject) => present(kind.as_ref(), models.load(&subject).await?),
        None => None,
    };
    if subject_given && subject.is_none() {
        return Ok(Err(CancelReason::SubjectGone));
    }
    if !allows(kind.as_ref(), recipient, subject.as_ref(), subject_given).await? {
        return Ok(Err(CancelReason::NoAccess));
    }
    if !preferences::enabled(kind.as_ref(), Channel::Mail, &recipient.reference(), &config).await? {
        return Ok(Err(CancelReason::Muted));
    }
    Ok(Ok(Entry {
        delivery,
        kind,
        subject,
    }))
}

async fn render(
    recipient: &Host,
    frequency: DigestFrequency,
    entries: &[Entry],
    models: &HostModels,
) -> Result<mail::DigestMail> {
    let config = NotificationsConfig::current();
    let max = usize::try_from(config.digest_max_items.get()).unwrap_or(50);
    let mut lines = Vec::new();
    for entry in entries.iter().take(max) {
        let payload = delivery::payload_of(&entry.delivery, recipient, entry.subject.clone(), models).await?;
        let (mut line, url) = mail::in_locale(recipient, || {
            let line = if mail::minimal(entry.kind.as_ref(), entry.subject.as_ref(), &config) {
                mail::line("mail.minimal_line", &[("app", &crate::types::app_name())])
            } else {
                entry.kind.digest_line(&payload)
            };
            (line, mail::safe_url(entry.kind.url(&payload).as_deref()))
        });
        if payload.count > 1 {
            line = format!("{line} ({})", payload.count);
        }
        let category = mail::in_locale(recipient, || CategoryDefinition::of(&entry.kind.category()).label);
        lines.push(DigestLine {
            context: entry.delivery.context_label.clone().unwrap_or_default(),
            category,
            line,
            url,
        });
    }
    Ok(mail::in_locale(recipient, || {
        mail::digest(recipient, frequency, lines, entries.len(), &config)
    }))
}

/// The run for a recipient, frequency and period, created when missing.
async fn first_or_create(
    recipient: &ModelRef,
    id: crate::HostKey,
    frequency: DigestFrequency,
    period: &str,
) -> Result<DigestRun> {
    let find = async || -> Result<Option<DigestRun>> {
        Ok(DigestRun::query()
            .filter(DigestRun::recipient_type.eq(recipient.kind.clone()))
            .filter(DigestRun::recipient_id.eq(id))
            .filter(DigestRun::frequency.eq(frequency))
            .filter(DigestRun::period.eq(period.to_owned()))
            .first()
            .await?)
    };
    if let Some(run) = find().await? {
        return Ok(run);
    }
    let kind = recipient.kind.clone();
    let period_owned = period.to_owned();
    let created = db::transaction(async move |_| {
        create!(DigestRun {
            recipient_type: kind,
            recipient_id: id,
            frequency: frequency,
            period: period_owned,
            status: DigestRunStatus::Pending,
            items_count: 0_i64,
            attempts: 0_i64,
        })
        .await
    })
    .await;
    match created {
        Ok(run) => Ok(run),
        Err(error) if laravel::db::is_unique_violation(&error) => {
            find().await?.ok_or_else(|| NotificationsError::from(error))
        }
        Err(error) => Err(error.into()),
    }
}

async fn claim(run: &DigestRun) -> Result<bool> {
    Ok(DigestRun::query()
        .filter(DigestRun::id.eq(run.id))
        .filter(DigestRun::status.eq(DigestRunStatus::Pending))
        .increment(DigestRun::attempts, 1)
        .status(DigestRunStatus::Sending)
        .claimed_at(None::<Timestamp>)
        .await?
        > 0)
}

async fn begin(run: &DigestRun) -> Result<bool> {
    Ok(DigestRun::query()
        .filter(DigestRun::id.eq(run.id))
        .filter(DigestRun::status.eq(DigestRunStatus::Sending))
        .filter(DigestRun::claimed_at.is_null())
        .update()
        .claimed_at(Some(crate::now()))
        .await?
        > 0)
}

async fn finish(run: &DigestRun, status: DigestRunStatus, entries_reason: Option<CancelReason>) -> Result<()> {
    let mut update = DigestRun::query()
        .filter(DigestRun::id.eq(run.id))
        .update()
        .status(status);
    if status == DigestRunStatus::Sent {
        update = update.sent_at(Some(crate::now()));
    }
    update.await?;
    if let Some(reason) = entries_reason {
        NotificationDelivery::query()
            .filter(NotificationDelivery::digest_run_id.eq(run.id))
            .filter(NotificationDelivery::status.eq(DeliveryStatus::Digest))
            .update()
            .status(DeliveryStatus::Failed)
            .cancel_reason(Some(reason))
            .open_key(None::<String>)
            .await?;
    }
    Ok(())
}

fn parked(
    kind: &str,
    id: crate::HostKey,
    frequency: DigestFrequency,
    period: &str,
) -> laravel::db::Builder<NotificationDelivery> {
    NotificationDelivery::query()
        .filter(NotificationDelivery::status.eq(DeliveryStatus::Digest))
        .filter(NotificationDelivery::digest_run_id.is_null())
        .filter(NotificationDelivery::recipient_type.eq(kind.to_owned()))
        .filter(NotificationDelivery::recipient_id.eq(id))
        .filter(NotificationDelivery::digest_frequency.eq(frequency))
        .filter(NotificationDelivery::digest_period.eq(period.to_owned()))
}

/// Starts due digest runs; the count started.
pub(crate) async fn send_due() -> Result<u64> {
    let config = NotificationsConfig::current();
    let now = crate::now();
    let mut started = 0;
    // The distinct groups only (PHP selects the four columns `distinct`): a backlog after
    // downtime never hydrates every parked delivery.
    let due: Vec<(String, crate::HostKey, Option<DigestFrequency>, Option<String>)> =
        db::table("notification_deliveries")
            .select([
                col("recipient_type"),
                col("recipient_id"),
                col("digest_frequency"),
                col("digest_period"),
            ])
            .distinct()
            .filter(col("status").eq(DeliveryStatus::Digest))
            .filter(col("digest_run_id").is_null())
            .filter(col("send_after").le(now))
            .filter(col("deleted_at").is_null())
            .get()
            .await?;
    let groups: BTreeSet<(String, crate::HostKey, DigestFrequency, String)> = due
        .into_iter()
        .filter_map(|(kind, id, frequency, period)| Some((kind, id, frequency?, period?)))
        .collect();
    let models = HostModels::current().await;
    for (kind, id, frequency, period) in groups {
        let reference = ModelRef::new(kind.clone(), id);
        let run = first_or_create(&reference, id, frequency, &period).await?;
        if run.status != DigestRunStatus::Pending {
            roll_over(&reference, id, frequency, &period, &models, &config).await?;
            continue;
        }
        let (kind_owned, period_owned, run_owned) = (kind.clone(), period.clone(), run.clone());
        let taken = db::transaction(async move |_| {
            if !claim(&run_owned).await.map_err(laravel::Error::from)? {
                return Ok(false);
            }
            parked(&kind_owned, id, frequency, &period_owned)
                .update()
                .digest_run_id(Some(run_owned.id))
                .await?;
            queue(SendDigestJob { run_id: run_owned.id })
                .await
                .map_err(laravel::Error::from)?;
            Ok(true)
        })
        .await?;
        if taken {
            started += 1;
        }
    }
    let retries = DigestRun::query()
        .filter(DigestRun::status.eq(DigestRunStatus::Pending))
        .filter(DigestRun::attempts.gt(0))
        .get()
        .await?;
    for run in retries {
        if claim(&run).await? {
            queue(SendDigestJob { run_id: run.id }).await?;
            started += 1;
        }
    }
    let waiting = DigestRun::query()
        .filter(DigestRun::status.eq(DigestRunStatus::Sending))
        .filter(DigestRun::claimed_at.is_null())
        .filter(DigestRun::updated_at.lt(time::sub(now, &config.digest_lease)))
        .get()
        .await?;
    for run in waiting {
        DigestRun::query()
            .filter(DigestRun::id.eq(run.id))
            .update()
            .updated_at(Some(now))
            .await?;
        queue(SendDigestJob { run_id: run.id }).await?;
    }
    Ok(started)
}

async fn roll_over(
    recipient: &ModelRef,
    id: crate::HostKey,
    frequency: DigestFrequency,
    period: &str,
    models: &HostModels,
    config: &NotificationsConfig,
) -> Result<()> {
    let now = crate::now();
    let (due, next) = match models.load(recipient).await? {
        None => (now, time::flush_period(now)),
        Some(loaded) => {
            let digest = preferences::digest(recipient, config).await?;
            if digest.frequency == DigestFrequency::Off || period.starts_with("off-") {
                (
                    now,
                    time::flush_period(Timestamp::from_second(now.as_second() + 60).unwrap_or(now)),
                )
            } else {
                let zone = time::zone_or_utc(&preferences::timezone_of(&loaded).await?);
                let quiet = preferences::quiet_hours(recipient, config).await?;
                digest_slot(now, &zone, frequency, digest.time.as_deref(), quiet.as_ref(), config)
            }
        }
    };
    if next == period {
        return Ok(());
    }
    parked(&recipient.kind, id, frequency, period)
        .update()
        .digest_period(Some(next))
        .send_after(Some(due))
        .await?;
    Ok(())
}

/// Sends one claimed run (PHP `SendDigestAction`).
pub(crate) async fn send(run_id: crate::NotificationId) -> Result<()> {
    let config = NotificationsConfig::current();
    let Some(run) = DigestRun::query().find(run_id).await? else {
        return Ok(());
    };
    if run.status != DigestRunStatus::Sending || !begin(&run).await? {
        return Ok(());
    }
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let Some(recipient) = models.load_live(&run.recipient()).await? else {
        return finish(&run, DigestRunStatus::Empty, Some(CancelReason::RecipientGone)).await;
    };
    let rows = NotificationDelivery::query()
        .filter(NotificationDelivery::digest_run_id.eq(run.id))
        .filter(NotificationDelivery::status.eq(DeliveryStatus::Digest))
        .order_by(NotificationDelivery::first_event_at)
        .order_by(NotificationDelivery::id)
        .get()
        .await?;
    let mut entries = Vec::new();
    for row in rows {
        let id = row.id;
        match entry(row, &recipient, &types, &models).await? {
            Ok(entry) => entries.push(entry),
            Err(reason) => {
                NotificationDelivery::query()
                    .filter(NotificationDelivery::id.eq(id))
                    .update()
                    .status(DeliveryStatus::Cancelled)
                    .cancel_reason(Some(reason))
                    .open_key(None::<String>)
                    .await?;
            }
        }
    }
    if entries.is_empty() {
        return finish(&run, DigestRunStatus::Empty, None).await;
    }
    // A failing render, address resolver or suppression list is a failed attempt, as PHP's one
    // `try` around them: reported, then retried until `max_attempts`, never left `sending`.
    let prepared = async {
        let digest = render(&recipient, run.frequency, &entries, &models).await?;
        let Some(address) = delivery::address_of(&recipient, None).await? else {
            return Ok(None);
        };
        let suppressed = delivery::suppressed(&address).await?;
        Ok::<_, NotificationsError>(Some((digest, address, suppressed)))
    }
    .await;
    let (digest, address, suppressed) = match prepared {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return finish(&run, DigestRunStatus::Failed, Some(CancelReason::NoAddress)).await,
        Err(error) => {
            laravel::report(error);
            return failed(&run, &config).await;
        }
    };
    if !suppressed.is_empty() {
        finish(&run, DigestRunStatus::Failed, Some(CancelReason::Suppressed)).await?;
        NotificationMailSuppressed {
            recipient: recipient.reference(),
            addresses: suppressed,
            delivery: None,
            digest_run: DigestRun::query().find(run.id).await?,
        }
        .dispatch()
        .await?;
        return Ok(());
    }
    if let Err(error) = laravel::mail::to(address.as_str())
        .send(NotificationMail::digest(digest))
        .await
    {
        laravel::report(error);
        return failed(&run, &config).await;
    }
    let ids: Vec<crate::NotificationId> = entries.iter().map(|entry| entry.delivery.id).collect();
    let count = i64::try_from(ids.len()).unwrap_or(i64::MAX);
    NotificationDelivery::query()
        .filter(NotificationDelivery::id.is_in(ids))
        .update()
        .status(DeliveryStatus::Sent)
        .sent_at(Some(crate::now()))
        .open_key(None::<String>)
        .await?;
    DigestRun::query()
        .filter(DigestRun::id.eq(run.id))
        .update()
        .items_count(count)
        .await?;
    finish(&run, DigestRunStatus::Sent, None).await?;
    if let Some(run) = DigestRun::query().find(run.id).await? {
        DigestSent { run, count }.dispatch().await?;
    }
    Ok(())
}

async fn failed(run: &DigestRun, config: &NotificationsConfig) -> Result<()> {
    let fresh = DigestRun::query().find(run.id).await?.unwrap_or_else(|| run.clone());
    if fresh.attempts >= config.max_attempts.get() {
        return finish(&fresh, DigestRunStatus::Failed, Some(CancelReason::Transport)).await;
    }
    DigestRun::query()
        .filter(DigestRun::id.eq(run.id))
        .filter(DigestRun::status.eq(DigestRunStatus::Sending))
        .update()
        .status(DigestRunStatus::Pending)
        .await?;
    Ok(())
}

/// The digest `user` would get now, or `None` with nothing parked (PHP `PreviewDigestAction`).
pub(crate) async fn preview(user: &Host) -> Result<Option<NotificationMail>> {
    let config = NotificationsConfig::current();
    let reference = user.reference();
    let types = TypeRegistry::current().await;
    let models = HostModels::current().await;
    let Some(id) = crate::key_types::user_key(&reference.id) else {
        return Ok(None);
    };
    let rows = NotificationDelivery::query()
        .filter(NotificationDelivery::recipient_type.eq(reference.kind.clone()))
        .filter(NotificationDelivery::recipient_id.eq(id))
        .filter(NotificationDelivery::status.eq(DeliveryStatus::Digest))
        .order_by(NotificationDelivery::first_event_at)
        .order_by(NotificationDelivery::id)
        .get()
        .await?;
    let mut entries = Vec::new();
    for row in rows {
        if let Ok(entry) = entry(row, user, &types, &models).await? {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    let frequency = match preferences::digest(&reference, &config).await?.frequency {
        DigestFrequency::Off => DigestFrequency::Daily,
        frequency => frequency,
    };
    Ok(Some(NotificationMail::digest(
        render(user, frequency, &entries, &models).await?,
    )))
}

/// Fails digest runs whose worker died.
pub(crate) async fn expire_stale(now: Timestamp, config: &NotificationsConfig) -> Result<u64> {
    let runs = DigestRun::query()
        .filter(DigestRun::status.eq(DigestRunStatus::Sending))
        .filter(DigestRun::claimed_at.lt(time::sub(now, &config.digest_lease)))
        .get()
        .await?;
    let count = runs.len() as u64;
    for run in runs {
        finish(&run, DigestRunStatus::Failed, Some(CancelReason::Unknown)).await?;
    }
    Ok(count)
}
