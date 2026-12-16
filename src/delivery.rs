//! Mail delivery: the state transitions of a delivery row (compare-and-set, so two workers never
//! send one mail), the address, suppression and throttle seams, and the send itself.

use std::sync::Arc;

use laravel::db;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::config::NotificationsConfig;
use crate::enums::{CancelReason, Channel, DeliveryStatus, Priority};
use crate::error::Result;
use crate::events::{
    NotificationMailFailed, NotificationMailHeld, NotificationMailSent, NotificationMailSuppressed,
    NotificationMailThrottled,
};
use crate::host::{Host, HostModels, identity};
use crate::models::NotificationDelivery;
use crate::sending::{SOURCE_TYPE, allows, present, split_stored};
use crate::types::{NotificationPayload, TypeRegistry};
use crate::{keys, mail, preferences, time};

/// Where a recipient's mail goes (PHP `ResolvesMailAddress`). Bind your own as
/// `Arc<dyn ResolvesMailAddress>`; the default reads [`crate::NotificationModel::notification_email`].
#[async_trait]
pub trait ResolvesMailAddress: Send + Sync + 'static {
    /// The address, or `None` (the mail is undeliverable).
    async fn address(&self, recipient: &Host, payload: Option<&NotificationPayload>) -> Result<Option<String>>;
}

/// The default address: the model's own.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelMailAddress;

#[async_trait]
impl ResolvesMailAddress for ModelMailAddress {
    async fn address(&self, recipient: &Host, _payload: Option<&NotificationPayload>) -> Result<Option<String>> {
        Ok(recipient.email())
    }
}

/// Addresses that must not receive mail (bounces, complaints). Bind your own as
/// `Arc<dyn SuppressionList>`; the default suppresses nothing.
#[async_trait]
pub trait SuppressionList: Send + Sync + 'static {
    /// Whether `address` is suppressed.
    async fn is_suppressed(&self, address: &str) -> Result<bool>;
}

/// Suppresses nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullSuppressionList;

#[async_trait]
impl SuppressionList for NullSuppressionList {
    async fn is_suppressed(&self, _address: &str) -> Result<bool> {
        Ok(false)
    }
}

/// One mail about to go out, as the throttle sees it.
#[derive(Clone, Debug)]
pub struct MailAttempt {
    /// The recipient.
    pub recipient: ModelRef,
    /// The type key.
    pub kind: String,
    /// Its priority.
    pub priority: Priority,
    /// The context key.
    pub context_key: Option<String>,
    /// The delivery.
    pub delivery_id: crate::NotificationId,
}

/// The mail rate limit (PHP `ThrottlesMail`). Bind your own as `Arc<dyn ThrottlesMail>`.
#[async_trait]
pub trait ThrottlesMail: Send + Sync + 'static {
    /// Counts the attempt: `None` when it may go, else when it may.
    async fn attempt(&self, attempt: &MailAttempt) -> Result<Option<Timestamp>>;

    /// Gives back an attempt whose send failed, so a transport error doesn't spend the limit.
    async fn refund(&self, attempt: &MailAttempt) -> Result<()> {
        let _ = attempt;
        Ok(())
    }
}

/// Fixed windows per recipient and per context, as Laravel's rate limiter counts them; urgent
/// mail is never limited.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultMailThrottle;

impl DefaultMailThrottle {
    fn caps(attempt: &MailAttempt, config: &NotificationsConfig) -> Vec<(String, i64, i64)> {
        let mut caps = Vec::new();
        if let Some(cap) = config.rate_limit_per_recipient() {
            caps.push((
                format!(
                    "notifications:mail:recipient:{}",
                    keys::digest(&identity(&attempt.recipient))
                ),
                cap.max,
                config.rate_limit_per_recipient_per.total_seconds().max(1),
            ));
        }
        if let (Some(context), Some(cap)) = (&attempt.context_key, config.rate_limit_per_context()) {
            caps.push((
                format!("notifications:mail:context:{}", keys::digest(context)),
                cap.max,
                config.rate_limit_per_context_per.total_seconds().max(1),
            ));
        }
        caps
    }

    async fn hit(key: &str, seconds: i64) -> Result<i64> {
        use laravel::time::ToSpan;
        // A span holds at most ~20,000 years: a longer configured window is clamped, never a panic.
        let seconds = seconds.clamp(1, MAX_WINDOW_SECONDS);
        let expires = crate::now().as_second().saturating_add(seconds);
        laravel::cache::add(&format!("{key}:timer"), expires, seconds.seconds()).await?;
        Ok(laravel::cache::increment_or_add(key, 1, seconds.seconds()).await?)
    }

    async fn give_back(key: &str) -> Result<()> {
        laravel::cache::decrement(key, 1).await?;
        Ok(())
    }
}

/// The longest throttle window a cache entry can hold (1,000 years).
const MAX_WINDOW_SECONDS: i64 = 31_556_952_000;

#[async_trait]
impl ThrottlesMail for DefaultMailThrottle {
    async fn attempt(&self, attempt: &MailAttempt) -> Result<Option<Timestamp>> {
        if attempt.priority == Priority::Urgent {
            return Ok(None);
        }
        let config = NotificationsConfig::current();
        let mut counted: Vec<String> = Vec::new();
        for (key, max, seconds) in Self::caps(attempt, &config) {
            let hits = Self::hit(&key, seconds).await?;
            counted.push(key.clone());
            if hits > max {
                for key in &counted {
                    Self::give_back(key).await?;
                }
                let expires: Option<i64> = laravel::cache::get(&format!("{key}:timer")).await?;
                let now = crate::now().as_second();
                let wait = expires.map_or(seconds, |expires| expires - now).max(1);
                return Ok(Some(
                    Timestamp::from_second(now + wait).unwrap_or_else(|_| crate::now()),
                ));
            }
        }
        Ok(None)
    }

    async fn refund(&self, attempt: &MailAttempt) -> Result<()> {
        if attempt.priority == Priority::Urgent {
            return Ok(());
        }
        let config = NotificationsConfig::current();
        for (key, _, _) in Self::caps(attempt, &config) {
            Self::give_back(&key).await?;
        }
        Ok(())
    }
}

async fn address_resolver() -> Arc<dyn ResolvesMailAddress> {
    match package_toolkit_for_rust_laravel::app::resolve::<dyn ResolvesMailAddress>().await {
        Ok(resolver) => Arc::from(resolver),
        Err(_) => Arc::new(ModelMailAddress),
    }
}

async fn suppression_list() -> Arc<dyn SuppressionList> {
    match package_toolkit_for_rust_laravel::app::resolve::<dyn SuppressionList>().await {
        Ok(list) => Arc::from(list),
        Err(_) => Arc::new(NullSuppressionList),
    }
}

async fn throttle() -> Arc<dyn ThrottlesMail> {
    match package_toolkit_for_rust_laravel::app::resolve::<dyn ThrottlesMail>().await {
        Ok(throttle) => Arc::from(throttle),
        Err(_) => Arc::new(DefaultMailThrottle),
    }
}

/// The address of `recipient`: trimmed, `None` when blank.
pub(crate) async fn address_of(recipient: &Host, payload: Option<&NotificationPayload>) -> Result<Option<String>> {
    Ok(address_resolver()
        .await
        .address(recipient, payload)
        .await?
        .map(|address| address.trim().to_owned())
        .filter(|address| !address.is_empty()))
}

/// The suppressed addresses among `address`.
pub(crate) async fn suppressed(address: &str) -> Result<Vec<String>> {
    Ok(if suppression_list().await.is_suppressed(address).await? {
        vec![address.to_owned()]
    } else {
        Vec::new()
    })
}

async fn reload(id: crate::NotificationId) -> Result<Option<NotificationDelivery>> {
    Ok(NotificationDelivery::query().find(id).await?)
}

/// Moves the delivery to sending when it is due and unclaimed by another worker.
pub(crate) async fn claim(id: crate::NotificationId) -> Result<bool> {
    let now = crate::now();
    let changed = NotificationDelivery::query()
        .filter(NotificationDelivery::id.eq(id))
        .filter(NotificationDelivery::source.eq(SOURCE_TYPE))
        .filter(NotificationDelivery::status.is_in([DeliveryStatus::Pending, DeliveryStatus::Held]))
        .filter(NotificationDelivery::send_after.le(now))
        .increment(NotificationDelivery::attempts, 1)
        .status(DeliveryStatus::Sending)
        .claimed_at(Some(now))
        .await?;
    Ok(changed > 0)
}

async fn transition(
    id: crate::NotificationId,
    from: DeliveryStatus,
    apply: impl FnOnce(
        laravel::db::Builder<NotificationDelivery>,
    ) -> <NotificationDelivery as laravel::model::Model>::MassUpdate,
) -> Result<bool> {
    let query = NotificationDelivery::query()
        .filter(NotificationDelivery::id.eq(id))
        .filter(NotificationDelivery::status.eq(from));
    Ok(apply(query).await? > 0)
}

/// Marks a delivery sent (keeping its dedupe key while the window is open).
pub(crate) async fn sent(delivery: &NotificationDelivery) -> Result<()> {
    let now = crate::now();
    let keep = delivery.window_ends_at.is_some_and(|ends| now < ends);
    let open_key = if keep { delivery.open_key.clone() } else { None };
    let changed = transition(delivery.id, DeliveryStatus::Sending, |query| {
        query
            .update()
            .status(DeliveryStatus::Sent)
            .sent_at(Some(now))
            .open_key(open_key)
    })
    .await?;
    if changed && let Some(delivery) = reload(delivery.id).await? {
        NotificationMailSent { delivery }.dispatch().await?;
    }
    Ok(())
}

/// Ends a delivery with `status` and `reason`, from `from`.
pub(crate) async fn finish(
    delivery: &NotificationDelivery,
    status: DeliveryStatus,
    reason: CancelReason,
    from: DeliveryStatus,
) -> Result<bool> {
    let changed = transition(delivery.id, from, |query| {
        query
            .update()
            .status(status)
            .cancel_reason(Some(reason))
            .open_key(None::<String>)
    })
    .await?;
    if changed
        && status == DeliveryStatus::Failed
        && let Some(delivery) = reload(delivery.id).await?
    {
        NotificationMailFailed { delivery, reason }.dispatch().await?;
    }
    Ok(changed)
}

async fn hold(delivery: &NotificationDelivery, until: Timestamp) -> Result<()> {
    let attempts = (delivery.attempts - 1).max(0);
    let changed = transition(delivery.id, DeliveryStatus::Sending, |query| {
        query
            .update()
            .status(DeliveryStatus::Held)
            .send_after(Some(until))
            .attempts(attempts)
            .claimed_at(None::<Timestamp>)
    })
    .await?;
    if changed && let Some(delivery) = reload(delivery.id).await? {
        NotificationMailHeld { delivery, until }.dispatch().await?;
    }
    Ok(())
}

async fn defer(delivery: &NotificationDelivery, until: Timestamp) -> Result<bool> {
    let attempts = (delivery.attempts - 1).max(0);
    transition(delivery.id, DeliveryStatus::Sending, |query| {
        query
            .update()
            .status(DeliveryStatus::Pending)
            .send_after(Some(until))
            .attempts(attempts)
            .claimed_at(None::<Timestamp>)
    })
    .await
}

async fn retry(delivery: &NotificationDelivery, at: Timestamp) -> Result<()> {
    transition(delivery.id, DeliveryStatus::Sending, |query| {
        query
            .update()
            .status(DeliveryStatus::Pending)
            .send_after(Some(at))
            .claimed_at(None::<Timestamp>)
    })
    .await?;
    Ok(())
}

/// Stamps `claimed_at` on deliveries handed to a job, so the sweep doesn't dispatch them twice.
pub(crate) async fn dispatched(ids: &[crate::NotificationId]) -> Result<()> {
    let now = crate::now();
    for chunk in ids.chunks(500) {
        NotificationDelivery::query()
            .filter(NotificationDelivery::id.is_in(chunk.to_vec()))
            .filter(NotificationDelivery::status.is_in([DeliveryStatus::Pending, DeliveryStatus::Held]))
            .update()
            .claimed_at(Some(now))
            .await?;
    }
    Ok(())
}

/// Sends one typed delivery (PHP `DeliverMailAction`).
#[allow(clippy::too_many_lines)] // The PHP twin's decision table, in its order.
pub(crate) async fn deliver(id: crate::NotificationId, types: &TypeRegistry, models: &HostModels) -> Result<()> {
    if !claim(id).await? {
        return Ok(());
    }
    let Some(delivery) = reload(id).await? else {
        return Ok(());
    };
    let config = NotificationsConfig::current();
    let cancel = async |reason| {
        finish(&delivery, DeliveryStatus::Cancelled, reason, DeliveryStatus::Sending)
            .await
            .map(|_| ())
    };
    let Some(kind) = types.get(&delivery.kind) else {
        return cancel(CancelReason::UnknownType).await;
    };
    let Some(recipient) = models.load_live(&delivery.recipient()).await? else {
        return cancel(CancelReason::RecipientGone).await;
    };
    let subject_given = delivery.subject_type.is_some();
    let subject = match delivery.subject() {
        Some(subject) => present(kind.as_ref(), models.load(&subject).await?),
        None => None,
    };
    if subject_given && subject.is_none() {
        return cancel(CancelReason::SubjectGone).await;
    }
    if !allows(kind.as_ref(), &recipient, subject.as_ref(), subject_given).await? {
        return cancel(CancelReason::NoAccess).await;
    }
    let reference = recipient.reference();
    if !preferences::enabled(kind.as_ref(), Channel::Mail, &reference, &config).await? {
        return cancel(CancelReason::Muted).await;
    }
    if kind.priority() != Priority::Urgent
        && let Some(quiet) = preferences::quiet_hours(&reference, &config).await?
    {
        let zone = time::zone_or_utc(&preferences::timezone_of(&recipient).await?);
        let now = crate::now();
        if quiet.is_quiet(now, &zone) {
            return hold(&delivery, quiet.end_after(now, &zone)).await;
        }
    }
    let payload = payload_of(&delivery, &recipient, subject, models).await?;
    let content = mail::in_locale(&recipient, || mail::typed(kind.as_ref(), &payload, &config));
    let address = match address_of(&recipient, Some(&payload)).await {
        Ok(address) => address,
        Err(error) => {
            laravel::report(error);
            finish(
                &delivery,
                DeliveryStatus::Failed,
                CancelReason::Render,
                DeliveryStatus::Sending,
            )
            .await?;
            return Ok(());
        }
    };
    let Some(address) = address else {
        finish(
            &delivery,
            DeliveryStatus::Undeliverable,
            CancelReason::NoAddress,
            DeliveryStatus::Sending,
        )
        .await?;
        return Ok(());
    };
    let suppressed = match suppressed(&address).await {
        Ok(suppressed) => suppressed,
        Err(error) => {
            laravel::report(error);
            return retry_or_fail(&delivery, &config).await;
        }
    };
    if !suppressed.is_empty() {
        if finish(
            &delivery,
            DeliveryStatus::Undeliverable,
            CancelReason::Suppressed,
            DeliveryStatus::Sending,
        )
        .await?
        {
            NotificationMailSuppressed {
                recipient: reference,
                addresses: suppressed,
                delivery: reload(id).await?,
                digest_run: None,
            }
            .dispatch()
            .await?;
        }
        return Ok(());
    }
    let attempt = MailAttempt {
        recipient: reference.clone(),
        kind: kind.key().to_owned(),
        priority: kind.priority(),
        context_key: delivery.context_key.clone(),
        delivery_id: id,
    };
    if config.rate_limit {
        match throttle().await.attempt(&attempt).await {
            Ok(Some(until)) => return limited(&delivery, until, &config).await,
            Ok(None) => {}
            Err(error) => {
                laravel::report(error);
                return retry_or_fail(&delivery, &config).await;
            }
        }
    }
    let message = mail::NotificationMail::typed(kind.key(), content);
    if let Err(error) = laravel::mail::to(address.as_str()).send(message).await {
        laravel::report(error);
        // A failed transport spends no rate limit (D-g; PHP's `RefundsMailAttempts` does the same).
        if config.rate_limit {
            let _ = throttle().await.refund(&attempt).await;
        }
        return retry_or_fail(&delivery, &config).await;
    }
    sent(&delivery).await
}

/// The payload a delivery renders from (PHP `DeliveryPayloads::payload`).
pub(crate) async fn payload_of(
    delivery: &NotificationDelivery,
    recipient: &Host,
    subject: Option<Host>,
    models: &HostModels,
) -> Result<NotificationPayload> {
    let (data, escalated, reminder) = split_stored(&delivery.data);
    let context = delivery.context_key.as_ref().map(|key| crate::host::ContextReference {
        key: key.clone(),
        label: delivery.context_label.clone().unwrap_or_else(|| key.clone()),
        kind: None,
        id: None,
    });
    let actor = match delivery.actor() {
        Some(actor) => models.load_live(&actor).await?,
        None => None,
    };
    Ok(NotificationPayload {
        kind: delivery.kind.clone(),
        recipient: Arc::clone(recipient),
        subject,
        subject_key: delivery.subject_id,
        actor,
        context,
        data,
        count: delivery.events_count,
        first_at: delivery.first_event_at,
        last_at: delivery.last_event_at,
        channel: Channel::Mail,
        escalated,
        reminder,
    })
}

async fn limited(delivery: &NotificationDelivery, until: Timestamp, config: &NotificationsConfig) -> Result<()> {
    if config.rate_limit_when_limited == "skip" {
        if finish(
            delivery,
            DeliveryStatus::Cancelled,
            CancelReason::RateLimited,
            DeliveryStatus::Sending,
        )
        .await?
            && let Some(delivery) = reload(delivery.id).await?
        {
            NotificationMailThrottled {
                delivery,
                until,
                deferred: false,
            }
            .dispatch()
            .await?;
        }
        return Ok(());
    }
    let floor = Timestamp::from_second(crate::now().as_second() + 1).unwrap_or(until);
    let until = until.max(floor);
    if defer(delivery, until).await?
        && let Some(delivery) = reload(delivery.id).await?
    {
        NotificationMailThrottled {
            delivery,
            until,
            deferred: true,
        }
        .dispatch()
        .await?;
    }
    Ok(())
}

async fn retry_or_fail(delivery: &NotificationDelivery, config: &NotificationsConfig) -> Result<()> {
    let fresh = reload(delivery.id).await?.unwrap_or_else(|| delivery.clone());
    let attempts = fresh.attempts;
    if attempts >= config.max_attempts.get() {
        finish(
            &fresh,
            DeliveryStatus::Failed,
            CancelReason::Transport,
            DeliveryStatus::Sending,
        )
        .await?;
        return Ok(());
    }
    let backoff = &config.backoff.0;
    let index = usize::try_from((attempts - 1).max(0))
        .unwrap_or(0)
        .min(backoff.len().saturating_sub(1));
    let seconds = backoff.get(index).copied().unwrap_or(60).max(1);
    let at = Timestamp::from_second(crate::now().as_second() + seconds).unwrap_or_else(|_| crate::now());
    retry(&fresh, at).await
}

/// Hands due deliveries to jobs (PHP `DispatchDueDeliveriesAction`); the count dispatched.
pub(crate) async fn dispatch_due() -> Result<u64> {
    let config = NotificationsConfig::current();
    let now = crate::now();
    let lease = time::sub(now, &config.mail_lease);
    let ids: Vec<crate::NotificationId> = NotificationDelivery::query()
        .filter(NotificationDelivery::status.is_in([DeliveryStatus::Pending, DeliveryStatus::Held]))
        .filter(NotificationDelivery::send_after.le(now))
        .filter(db::any([
            NotificationDelivery::claimed_at.is_null(),
            NotificationDelivery::claimed_at.lt(lease),
        ]))
        .order_by(NotificationDelivery::send_after)
        .limit(1000)
        .pluck(NotificationDelivery::id)
        .await?;
    dispatched(&ids).await?;
    for id in &ids {
        crate::jobs::queue(crate::jobs::DeliverMailJob { delivery_id: *id }).await?;
    }
    Ok(ids.len() as u64)
}

/// Fails deliveries and digests whose worker died, and frees stuck reminders.
pub(crate) async fn expire_stale_claims() -> Result<u64> {
    let config = NotificationsConfig::current();
    let now = crate::now();
    let mut expired = 0;
    let stale = NotificationDelivery::query()
        .filter(NotificationDelivery::status.eq(DeliveryStatus::Sending))
        .filter(NotificationDelivery::claimed_at.lt(time::sub(now, &config.mail_lease)))
        .get()
        .await?;
    for delivery in stale {
        if finish(
            &delivery,
            DeliveryStatus::Failed,
            CancelReason::Unknown,
            DeliveryStatus::Sending,
        )
        .await?
        {
            expired += 1;
        }
    }
    expired += crate::digests::expire_stale(now, &config).await?;
    expired += crate::remind::expire_stale(now, &config).await?;
    Ok(expired)
}
