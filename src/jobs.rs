//! The package's queued jobs. They carry ids and references, nothing request-scoped. A queued job
//! runs in `APP_LOCALE` (a recipient's own locale still wins), like a PHP worker: the dispatcher's
//! locale does not travel. Inline runs (queueing off) keep the caller's locale, as in PHP.

use laravel::queue::{Job, Queueable, job};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::config::NotificationsConfig;
use crate::host::{ContextReference, HostModels};
use crate::sending::{PreparedSend, deliver_to_recipient, present};
use crate::types::{ReminderReference, TypeRegistry};

/// Queues `job` after the surrounding transaction commits, on the configured connection and queue,
/// or runs it then when queueing is off (PHP `Queues::dispatch`).
pub(crate) async fn queue<J: Job + Clone>(job: J) -> crate::error::Result<()> {
    laravel::db::after_commit(move || async move {
        let config = NotificationsConfig::current();
        if !config.queue_enabled {
            return laravel::queue::dispatch_sync(job).await;
        }
        let mut pending = laravel::queue::dispatch(job);
        if !config.queue_connection.trim().is_empty() {
            pending = pending.on_connection(config.queue_connection.trim());
        }
        if !config.queue_name.trim().is_empty() {
            pending = pending.on_queue(config.queue_name.trim());
        }
        // Marks the payload's context so the job renders in `APP_LOCALE`, then unmarks the caller.
        laravel::context::add_hidden(IN_APP_LOCALE, true);
        let dispatched = pending.await.map(|_| ());
        laravel::context::forget_hidden(IN_APP_LOCALE);
        dispatched
    })
    .await?;
    Ok(())
}

/// The hidden context mark of a queued job (see the module docs).
const IN_APP_LOCALE: &str = "notifications.in_app_locale";

/// A queued job starts in `APP_LOCALE`, as a PHP worker does.
fn app_locale() {
    if laravel::context::get_hidden::<bool>(IN_APP_LOCALE) == Some(true) {
        laravel::context::forget_hidden(IN_APP_LOCALE);
        let locale = package_toolkit_for_rust_laravel::locale::config().locale;
        package_toolkit_for_rust_laravel::locale::set(locale);
    }
}

/// Sends one mail delivery.
#[derive(Debug, Clone, Queueable)]
pub struct DeliverMailJob {
    /// The delivery.
    pub delivery_id: crate::NotificationId,
}

#[job(name = "notifications.deliver-mail")]
impl DeliverMailJob {
    async fn handle(self) -> laravel::Result<()> {
        app_locale();
        let types = TypeRegistry::current().await;
        let models = HostModels::current().await;
        crate::delivery::deliver(self.delivery_id, &types, &models).await?;
        Ok(())
    }
}

/// Delivers a fanned-out send to one chunk of recipients.
#[derive(Debug, Clone, Queueable)]
pub struct DeliverToRecipientsJob {
    /// The type key.
    pub kind: String,
    /// The subject.
    pub subject: Option<ModelRef>,
    /// The chunk.
    pub recipients: Vec<ModelRef>,
    /// The data.
    pub data: Map<String, Value>,
    /// The actor.
    pub actor: Option<ModelRef>,
    /// The resolved context.
    pub context: Option<ContextReference>,
    /// The idempotency key (a generated one for an unkeyed fan-out).
    pub idempotency_key: Option<String>,
    /// The escalation level.
    pub escalation_level: i64,
    /// The reminder row.
    pub reminder_id: Option<crate::NotificationId>,
    /// The reminder.
    pub reminder: Option<ReminderReference>,
}

#[job(name = "notifications.deliver-to-recipients")]
impl DeliverToRecipientsJob {
    async fn handle(self) -> laravel::Result<()> {
        app_locale();
        let types = TypeRegistry::current().await;
        let models = HostModels::current().await;
        let Some(kind) = types.get(&self.kind) else {
            return Ok(());
        };
        let loaded_subject = match &self.subject {
            Some(subject) => models.load(subject).await?,
            None => None,
        };
        let subject = present(kind.as_ref(), loaded_subject.clone());
        let actor = match &self.actor {
            Some(actor) => models.load(actor).await?,
            None => None,
        };
        let send = PreparedSend {
            kind,
            subject,
            loaded_subject,
            subject_given: self.subject.is_some(),
            data: self.data,
            actor,
            context: self.context,
            idempotency_key: self.idempotency_key,
            escalation_level: self.escalation_level,
            reminder_id: self.reminder_id,
            reminder: self.reminder,
            at: crate::now(),
        };
        // The chunk in one query per morph, delivered in the order it was given.
        let loaded = models.load_many(&self.recipients).await?;
        for reference in &self.recipients {
            let Some(id) = crate::key_types::user_key(&reference.id) else {
                continue;
            };
            let key = crate::host::identity(&ModelRef::new(reference.kind.clone(), id));
            if let Some(recipient) = loaded.get(&key) {
                Box::pin(deliver_to_recipient(&send, recipient)).await?;
            }
        }
        Ok(())
    }
}

/// Sends one digest run.
#[derive(Debug, Clone, Queueable)]
pub struct SendDigestJob {
    /// The run.
    pub run_id: crate::NotificationId,
}

#[job(name = "notifications.send-digest")]
impl SendDigestJob {
    async fn handle(self) -> laravel::Result<()> {
        app_locale();
        crate::digests::send(self.run_id).await?;
        Ok(())
    }
}
