//! Notification types: the trait a host implements (or the fluent [`TypeBuilder`]), what a type
//! renders from ([`NotificationPayload`]), and the registry that validates and finds them.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::translation;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::NAMESPACE;
use crate::config::NotificationsConfig;
use crate::enums::{Channel, MailStrategy, Priority};
use crate::error::{NotificationsError, Result, TypeProblem};
use crate::host::{Context, ContextReference, Host, HostModels, NotificationModel, PolicyVerdict, downcast};
use crate::reminders::ReminderRule;
use crate::time::Duration;

/// The longest collapsing window: one day.
pub const MAX_WINDOW_SECONDS: i64 = 86_400;

/// The reminder a notification came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ReminderReference {
    /// The reminder row.
    pub id: crate::NotificationId,
    /// Its rule key.
    pub rule: Option<String>,
    /// Its signed offset.
    pub offset: Option<String>,
    /// When it was due.
    pub due_at: Timestamp,
    /// Its escalation level (0 for a reminder).
    pub level: i64,
}

/// What a type renders from: one recipient's view of one (collapsed) notification.
#[derive(Clone, Debug)]
pub struct NotificationPayload {
    /// The type key.
    pub kind: String,
    /// The recipient.
    pub recipient: Host,
    /// The subject, when loaded.
    pub subject: Option<Host>,
    /// The subject's key, also when the subject is gone.
    pub subject_key: Option<crate::SubjectKey>,
    /// Who acted.
    pub actor: Option<Host>,
    /// The context.
    pub context: Option<ContextReference>,
    /// The data (of the latest event).
    pub data: Map<String, Value>,
    /// How many events collapsed into it.
    pub count: i64,
    /// The first event.
    pub first_at: Timestamp,
    /// The latest event.
    pub last_at: Timestamp,
    /// The channel rendering it.
    pub channel: Channel,
    /// Whether it is an escalation.
    pub escalated: bool,
    /// The reminder it came from.
    pub reminder: Option<ReminderReference>,
}

impl NotificationPayload {
    /// The data value `key` as a string (numbers written out), or `None`.
    #[must_use]
    pub fn data_str(&self, key: &str) -> Option<String> {
        match self.data.get(key)? {
            Value::String(value) => Some(value.clone()),
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(if *flag { "1" } else { "" }.to_owned()),
            _ => None,
        }
    }

    /// The subject as an `M`.
    #[must_use]
    pub fn subject_as<M: NotificationModel>(&self) -> Option<&M> {
        self.subject.as_ref().and_then(downcast::<M>)
    }

    /// The recipient as an `M`.
    #[must_use]
    pub fn recipient_as<M: NotificationModel>(&self) -> Option<&M> {
        downcast::<M>(&self.recipient)
    }

    /// The actor as an `M`.
    #[must_use]
    pub fn actor_as<M: NotificationModel>(&self) -> Option<&M> {
        self.actor.as_ref().and_then(downcast::<M>)
    }
}

/// A mail being built: Laravel's `MailMessage` lines. Lines added before the action are intro
/// lines, lines after it outro lines.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MailContent {
    /// The subject.
    pub subject: String,
    /// The greeting.
    pub greeting: Option<String>,
    /// Lines above the action.
    pub intro: Vec<String>,
    /// The action button: text and url.
    pub action: Option<(String, String)>,
    /// Lines below the action.
    pub outro: Vec<String>,
    /// Extra headers (`List-Unsubscribe`).
    #[serde(skip)]
    pub headers: Vec<(String, String)>,
}

impl MailContent {
    /// A mail with `subject`.
    pub fn new(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            ..Self::default()
        }
    }

    /// Sets the greeting.
    #[must_use]
    pub fn greeting(mut self, greeting: impl Into<String>) -> Self {
        self.greeting = Some(greeting.into());
        self
    }

    /// Adds a line (above the action until one is set, then below it).
    #[must_use]
    pub fn line(mut self, line: impl Into<String>) -> Self {
        if self.action.is_some() {
            self.outro.push(line.into());
        } else {
            self.intro.push(line.into());
        }
        self
    }

    /// Sets the action button.
    #[must_use]
    pub fn action(mut self, text: impl Into<String>, url: impl Into<String>) -> Self {
        self.action = Some((text.into(), url.into()));
        self
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// The default access check (PHP `NotificationType::canAccess`): yes without a subject, else the
/// subject's registered policy ability.
async fn default_access(key: &str, recipient: &Host, subject: Option<&Host>) -> Result<bool> {
    let Some(subject) = subject else {
        return Ok(true);
    };
    match HostModels::current().await.check_policy(recipient, subject).await? {
        PolicyVerdict::Decided(allowed) => Ok(allowed),
        PolicyVerdict::OtherRecipient => Ok(false),
        PolicyVerdict::Missing => Err(NotificationsError::MissingAccessCheck {
            kind: key.to_owned(),
            subject: subject.reference().kind,
        }),
    }
}

/// A notification type (the PHP `NotificationType`). Only [`key`](Self::key) and
/// [`title`](Self::title) are required; a type with a subject must also implement
/// [`can_access`](Self::can_access).
#[async_trait]
pub trait NotificationType: Send + Sync + 'static {
    /// The key: lowercase letters, digits and underscores, dot-separated, at most 100 bytes.
    fn key(&self) -> &str;

    /// The title: the inbox line and the mail subject.
    fn title(&self, payload: &NotificationPayload) -> String;

    /// The category it is grouped and muted by.
    fn category(&self) -> String {
        "general".to_owned()
    }

    /// The label on a settings screen: the host line `notifications.types.<key>.label`, else the
    /// key in headline case.
    fn label(&self) -> String {
        host_line(&format!("notifications.types.{}.label", self.key()))
            .unwrap_or_else(|| headline(&self.key().replace('.', " ")))
    }

    /// The description: the host line `notifications.types.<key>.description`.
    fn description(&self) -> Option<String> {
        host_line(&format!("notifications.types.{}.description", self.key()))
    }

    /// The channels it can use.
    fn channels(&self) -> Vec<Channel> {
        vec![Channel::Inbox, Channel::Mail]
    }

    /// Whether `channel` is on until the user decides.
    fn enabled_by_default(&self, channel: Channel) -> bool {
        let _ = channel;
        true
    }

    /// Whether the user can switch it off (a mandatory type can't).
    fn mandatory(&self) -> bool {
        false
    }

    /// Its priority.
    fn priority(&self) -> Priority {
        Priority::Normal
    }

    /// Whether its mail may wait for the digest (low priority only).
    fn digestible(&self) -> bool {
        false
    }

    /// The collapsing window (`PT15M`, `15 minutes`; at most a day), or none.
    fn window(&self) -> Option<String> {
        None
    }

    /// The mail strategy, or `None` for `NOTIFICATIONS_MAIL_STRATEGY`.
    fn mail_strategy(&self) -> Option<MailStrategy> {
        None
    }

    /// The subject model's morph name, or `None` for a type without a subject.
    fn subject(&self) -> Option<&str> {
        None
    }

    /// Whether `recipient` may see `subject`. Without a subject: yes. With one, the default asks
    /// the subject's policy ability, registered with
    /// [`NotificationsServiceProvider::policy`](crate::NotificationsServiceProvider::policy) (PHP:
    /// the Gate ability `notifications.access.ability` on the subject). A subject with a policy
    /// for other recipient models only denies this one; a subject with no policy fails with
    /// [`NotificationsError::MissingAccessCheck`], so override this or register a policy.
    async fn can_access(&self, recipient: &Host, subject: Option<&Host>) -> Result<bool> {
        default_access(self.key(), recipient, subject).await
    }

    /// Whether a soft-deleted subject still notifies.
    fn allows_trashed_subject(&self) -> bool {
        false
    }

    /// The subject of a minimal (sensitive) mail.
    fn minimal_title(&self) -> String {
        translation::trans_with(&format!("{NAMESPACE}::mail.minimal_subject"), &[("app", &app_name())])
    }

    /// The context items about `subject` are grouped by.
    fn context(&self, subject: Option<&Host>) -> Option<Context> {
        let _ = subject;
        None
    }

    /// Whether the actor is notified too.
    fn notify_actor(&self) -> bool {
        false
    }

    /// Whether mail about `subject` hides the details.
    fn sensitive(&self, subject: Option<&Host>) -> bool {
        let _ = subject;
        false
    }

    /// The body.
    fn body(&self, payload: &NotificationPayload) -> Option<String> {
        let _ = payload;
        None
    }

    /// The url.
    fn url(&self, payload: &NotificationPayload) -> Option<String> {
        let _ = payload;
        None
    }

    /// The mail button's text.
    fn action_text(&self, payload: &NotificationPayload) -> String {
        let _ = payload;
        translation::trans(&format!("{NAMESPACE}::mail.view"))
    }

    /// The line in a digest.
    fn digest_line(&self, payload: &NotificationPayload) -> String {
        self.title(payload)
    }

    /// Changes the mail before it is sent.
    fn mail(&self, message: MailContent, payload: &NotificationPayload) -> MailContent {
        let _ = payload;
        message
    }

    /// The data an API may show.
    fn public_data(&self, data: Map<String, Value>) -> Map<String, Value> {
        data
    }

    /// The reminder rules.
    fn reminders(&self) -> Vec<ReminderRule> {
        Vec::new()
    }
}

fn host_line(key: &str) -> Option<String> {
    translation::has(key).then(|| translation::trans(key))
}

/// The app's name (`APP_NAME`).
pub(crate) fn app_name() -> String {
    crate::config::framework().map_or_else(|| "Laravel".to_owned(), |config| config.app.name.clone())
}

/// Laravel's `Str::headline`: words split on spaces, underscores, dashes and case changes,
/// each capitalised.
#[must_use]
pub fn headline(value: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for chunk in value.split(|c: char| c.is_whitespace() || c == '_' || c == '-') {
        let mut word = String::new();
        let mut previous_lower = false;
        for character in chunk.chars() {
            if character.is_uppercase() && previous_lower && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            previous_lower = character.is_lowercase() || character.is_ascii_digit();
            word.push(character);
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words
        .iter()
        .map(|word| {
            let mut characters = word.chars();
            characters
                .next()
                .map_or_else(String::new, |first| first.to_uppercase().chain(characters).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

type PayloadHook<T> = Arc<dyn Fn(&NotificationPayload) -> T + Send + Sync>;
type SubjectHook<T> = Arc<dyn Fn(Option<&Host>) -> T + Send + Sync>;
type AccessHook = Arc<dyn Fn(&Host, Option<&Host>) -> bool + Send + Sync>;
type MailHook = Arc<dyn Fn(MailContent, &NotificationPayload) -> MailContent + Send + Sync>;

/// A type defined fluently (`TypeBuilder::new(key)…make()`).
// The PHP builder's flags (mandatory, digestible, sensitive, notify actor, …), one per setter.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
pub struct DefinedType {
    key: String,
    category: Option<String>,
    label: Option<String>,
    description: Option<String>,
    channels: Option<Vec<Channel>>,
    defaults: BTreeMap<Channel, bool>,
    mandatory: bool,
    priority: Priority,
    digestible: bool,
    window: Option<String>,
    mail_strategy: Option<MailStrategy>,
    subject: Option<String>,
    allows_trashed_subject: bool,
    notify_actor: bool,
    title: Option<PayloadHook<String>>,
    body: Option<PayloadHook<Option<String>>>,
    url: Option<PayloadHook<Option<String>>>,
    access: Option<AccessHook>,
    context: Option<SubjectHook<Option<Context>>>,
    sensitive: Option<SubjectHook<bool>>,
    mail: Option<MailHook>,
    reminders: Vec<ReminderRule>,
}

impl fmt::Debug for DefinedType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DefinedType")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl NotificationType for DefinedType {
    fn key(&self) -> &str {
        &self.key
    }

    fn title(&self, payload: &NotificationPayload) -> String {
        self.title.as_ref().map_or_else(|| self.label(), |title| title(payload))
    }

    fn category(&self) -> String {
        self.category.clone().unwrap_or_else(|| "general".to_owned())
    }

    fn label(&self) -> String {
        self.label.clone().unwrap_or_else(|| {
            host_line(&format!("notifications.types.{}.label", self.key))
                .unwrap_or_else(|| headline(&self.key.replace('.', " ")))
        })
    }

    fn description(&self) -> Option<String> {
        self.description
            .clone()
            .or_else(|| host_line(&format!("notifications.types.{}.description", self.key)))
    }

    fn channels(&self) -> Vec<Channel> {
        self.channels
            .clone()
            .unwrap_or_else(|| vec![Channel::Inbox, Channel::Mail])
    }

    fn enabled_by_default(&self, channel: Channel) -> bool {
        self.defaults.get(&channel).copied().unwrap_or(true)
    }

    fn mandatory(&self) -> bool {
        self.mandatory
    }

    fn priority(&self) -> Priority {
        self.priority
    }

    fn digestible(&self) -> bool {
        self.digestible
    }

    fn window(&self) -> Option<String> {
        self.window.clone()
    }

    fn mail_strategy(&self) -> Option<MailStrategy> {
        self.mail_strategy
    }

    fn subject(&self) -> Option<&str> {
        self.subject.as_deref()
    }

    async fn can_access(&self, recipient: &Host, subject: Option<&Host>) -> Result<bool> {
        match &self.access {
            Some(access) => Ok(access(recipient, subject)),
            None => default_access(&self.key, recipient, subject).await,
        }
    }

    fn allows_trashed_subject(&self) -> bool {
        self.allows_trashed_subject
    }

    fn context(&self, subject: Option<&Host>) -> Option<Context> {
        self.context.as_ref().and_then(|context| context(subject))
    }

    fn notify_actor(&self) -> bool {
        self.notify_actor
    }

    fn sensitive(&self, subject: Option<&Host>) -> bool {
        self.sensitive.as_ref().is_some_and(|sensitive| sensitive(subject))
    }

    fn body(&self, payload: &NotificationPayload) -> Option<String> {
        self.body.as_ref().and_then(|body| body(payload))
    }

    fn url(&self, payload: &NotificationPayload) -> Option<String> {
        self.url.as_ref().and_then(|url| url(payload))
    }

    fn mail(&self, message: MailContent, payload: &NotificationPayload) -> MailContent {
        match &self.mail {
            Some(mail) => mail(message, payload),
            None => message,
        }
    }

    fn reminders(&self) -> Vec<ReminderRule> {
        self.reminders.clone()
    }
}

/// Defines a type fluently (PHP `TypeBuilder`).
#[derive(Clone, Debug)]
#[must_use]
pub struct TypeBuilder {
    defined: DefinedType,
}

impl TypeBuilder {
    /// A builder for the type `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            defined: DefinedType {
                key: key.into(),
                category: None,
                label: None,
                description: None,
                channels: None,
                defaults: BTreeMap::new(),
                mandatory: false,
                priority: Priority::Normal,
                digestible: false,
                window: None,
                mail_strategy: None,
                subject: None,
                allows_trashed_subject: false,
                notify_actor: false,
                title: None,
                body: None,
                url: None,
                access: None,
                context: None,
                sensitive: None,
                mail: None,
                reminders: Vec::new(),
            },
        }
    }

    /// The category.
    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.defined.category = Some(category.into());
        self
    }

    /// The label and description.
    pub fn label(mut self, label: impl Into<String>, description: Option<&str>) -> Self {
        self.defined.label = Some(label.into());
        self.defined.description = description.map(str::to_owned);
        self
    }

    /// The channels.
    pub fn channels(mut self, channels: impl IntoIterator<Item = Channel>) -> Self {
        self.defined.channels = Some(channels.into_iter().collect());
        self
    }

    /// `channel` is off until the user switches it on.
    pub fn opt_in(mut self, channel: Channel) -> Self {
        self.defined.defaults.insert(channel, false);
        self
    }

    /// Mandatory.
    pub fn mandatory(mut self, mandatory: bool) -> Self {
        self.defined.mandatory = mandatory;
        self
    }

    /// The priority.
    pub fn priority(mut self, priority: Priority) -> Self {
        self.defined.priority = priority;
        self
    }

    /// Digestible.
    pub fn digestible(mut self, digestible: bool) -> Self {
        self.defined.digestible = digestible;
        self
    }

    /// The collapsing window.
    pub fn window(mut self, window: Option<&str>) -> Self {
        self.defined.window = window.map(str::to_owned);
        self
    }

    /// The mail strategy.
    pub fn mail_strategy(mut self, strategy: MailStrategy) -> Self {
        self.defined.mail_strategy = Some(strategy);
        self
    }

    /// The subject model.
    pub fn subject<M: NotificationModel>(mut self, allows_trashed: bool) -> Self {
        self.defined.subject = Some(M::META.morph.to_owned());
        self.defined.allows_trashed_subject = allows_trashed;
        self
    }

    /// The subject model, by morph name.
    pub fn subject_morph(mut self, morph: impl Into<String>, allows_trashed: bool) -> Self {
        self.defined.subject = Some(morph.into());
        self.defined.allows_trashed_subject = allows_trashed;
        self
    }

    /// Notifies the actor too.
    pub fn notify_actor(mut self, notify: bool) -> Self {
        self.defined.notify_actor = notify;
        self
    }

    /// The title.
    pub fn title(mut self, title: impl Fn(&NotificationPayload) -> String + Send + Sync + 'static) -> Self {
        self.defined.title = Some(Arc::new(title));
        self
    }

    /// The body.
    pub fn body(mut self, body: impl Fn(&NotificationPayload) -> Option<String> + Send + Sync + 'static) -> Self {
        self.defined.body = Some(Arc::new(body));
        self
    }

    /// The url.
    pub fn url(mut self, url: impl Fn(&NotificationPayload) -> Option<String> + Send + Sync + 'static) -> Self {
        self.defined.url = Some(Arc::new(url));
        self
    }

    /// The access check.
    pub fn access(mut self, check: impl Fn(&Host, Option<&Host>) -> bool + Send + Sync + 'static) -> Self {
        self.defined.access = Some(Arc::new(check));
        self
    }

    /// The context.
    pub fn context(mut self, context: impl Fn(Option<&Host>) -> Option<Context> + Send + Sync + 'static) -> Self {
        self.defined.context = Some(Arc::new(context));
        self
    }

    /// Sensitive subjects.
    pub fn sensitive(mut self, sensitive: impl Fn(Option<&Host>) -> bool + Send + Sync + 'static) -> Self {
        self.defined.sensitive = Some(Arc::new(sensitive));
        self
    }

    /// The mail tweak.
    pub fn mail(
        mut self,
        mail: impl Fn(MailContent, &NotificationPayload) -> MailContent + Send + Sync + 'static,
    ) -> Self {
        self.defined.mail = Some(Arc::new(mail));
        self
    }

    /// The reminder rules.
    pub fn reminders(mut self, rules: impl IntoIterator<Item = ReminderRule>) -> Self {
        self.defined.reminders = rules.into_iter().collect();
        self
    }

    /// The type.
    #[must_use]
    pub fn make(self) -> DefinedType {
        self.defined
    }

    /// Registers the type.
    pub async fn register(self) -> Result<()> {
        TypeRegistry::current().await.register(Arc::new(self.defined))
    }
}

/// A registered type, for a settings screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TypeDefinition {
    /// The key.
    pub key: String,
    /// The category.
    pub category: String,
    /// The label.
    pub label: String,
    /// The description.
    pub description: Option<String>,
    /// The channels.
    pub channels: Vec<Channel>,
    /// The channels on by default.
    pub default_channels: Vec<Channel>,
    /// Whether it can't be switched off.
    pub mandatory: bool,
    /// Its priority.
    pub priority: Priority,
    /// Whether it may be digested.
    pub digestible: bool,
}

impl TypeDefinition {
    /// The definition of `kind`.
    #[must_use]
    pub fn of(kind: &dyn NotificationType) -> Self {
        let channels = kind.channels();
        Self {
            key: kind.key().to_owned(),
            category: kind.category(),
            label: kind.label(),
            description: kind.description(),
            default_channels: channels
                .iter()
                .copied()
                .filter(|channel| kind.enabled_by_default(*channel))
                .collect(),
            channels,
            mandatory: kind.mandatory(),
            priority: kind.priority(),
            digestible: kind.digestible(),
        }
    }
}

/// A category, with its label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CategoryDefinition {
    /// The key.
    pub key: String,
    /// The label: the host line `notifications.categories.<key>`, the package's
    /// `notifications::preferences.categories.<key>`, else the key in headline case.
    pub label: String,
}

impl CategoryDefinition {
    /// The category `key`.
    #[must_use]
    pub fn of(key: &str) -> Self {
        let label = host_line(&format!("notifications.categories.{key}"))
            .or_else(|| host_line(&format!("{NAMESPACE}::preferences.categories.{key}")))
            .unwrap_or_else(|| headline(&key.replace('.', " ")));
        Self {
            key: key.to_owned(),
            label,
        }
    }
}

/// The registered types, in registration order.
#[derive(Clone, Default)]
pub struct TypeRegistry {
    types: Arc<RwLock<Vec<Arc<dyn NotificationType>>>>,
    booted: Arc<std::sync::atomic::AtomicBool>,
}

impl fmt::Debug for TypeRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.keys()).finish()
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 100
        && key.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
}

impl TypeRegistry {
    /// The registry in the container, or an empty one outside an application.
    pub async fn current() -> Self {
        package_toolkit_for_rust_laravel::app::resolve::<Self>()
            .await
            .map_or_default(|types| (*types).clone())
    }

    /// Validates and registers `kind`.
    pub fn register(&self, kind: Arc<dyn NotificationType>) -> Result<()> {
        validate(kind.as_ref())?;
        let mut types = self.types.write().unwrap_or_else(PoisonError::into_inner);
        if types.iter().any(|existing| existing.key() == kind.key()) {
            return Err(NotificationsError::DuplicateType {
                kind: kind.key().to_owned(),
                first: kind.key().to_owned(),
                second: kind.key().to_owned(),
            });
        }
        let key = kind.key().to_owned();
        types.push(kind);
        drop(types);
        if self.booted.load(std::sync::atomic::Ordering::SeqCst)
            && let Some(kind) = self.get(&key)
        {
            self.validate_escalations(Some(kind.as_ref()))?;
        }
        Ok(())
    }

    pub(crate) fn boot(&self) -> Result<()> {
        self.booted.store(true, std::sync::atomic::Ordering::SeqCst);
        self.validate_escalations(None)
    }

    fn validate_escalations(&self, only: Option<&dyn NotificationType>) -> Result<()> {
        let all = self.all();
        let check = |kind: &dyn NotificationType| -> Result<()> {
            for rule in kind.reminders() {
                for level in rule.escalation_rules() {
                    if let Some(level_type) = &level.kind {
                        let takes = match (kind.subject(), self.get(level_type)) {
                            (Some(subject), Some(other)) => other.subject() == Some(subject),
                            _ => false,
                        };
                        if !takes {
                            return Err(NotificationsError::InvalidEscalationType {
                                kind: kind.key().to_owned(),
                                escalation: level_type.clone(),
                            });
                        }
                    }
                }
            }
            Ok(())
        };
        match only {
            Some(kind) => check(kind),
            None => all.iter().try_for_each(|kind| check(kind.as_ref())),
        }
    }

    /// Every type, in registration order.
    #[must_use]
    pub fn all(&self) -> Vec<Arc<dyn NotificationType>> {
        self.types.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Every key.
    #[must_use]
    pub fn keys(&self) -> Vec<String> {
        self.all().iter().map(|kind| kind.key().to_owned()).collect()
    }

    /// The type `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Arc<dyn NotificationType>> {
        self.types
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|kind| kind.key() == key)
            .cloned()
    }

    /// The type `key`, or [`NotificationsError::UnknownType`].
    pub fn find(&self, key: &str) -> Result<Arc<dyn NotificationType>> {
        self.get(key)
            .ok_or_else(|| NotificationsError::UnknownType { kind: key.to_owned() })
    }

    /// Whether `key` is registered.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Whether a registered type uses `category`.
    #[must_use]
    pub fn has_category(&self, category: &str) -> bool {
        self.all().iter().any(|kind| kind.category() == category)
    }

    /// The categories in use, in first-use order.
    #[must_use]
    pub fn categories(&self) -> Vec<CategoryDefinition> {
        let mut seen = Vec::new();
        for kind in self.all() {
            let category = kind.category();
            if !seen.contains(&category) {
                seen.push(category);
            }
        }
        seen.iter().map(|key| CategoryDefinition::of(key)).collect()
    }

    /// The types whose subject is the morph `subject`.
    #[must_use]
    pub fn for_subject(&self, subject: &str) -> Vec<Arc<dyn NotificationType>> {
        self.all()
            .into_iter()
            .filter(|kind| kind.subject() == Some(subject))
            .collect()
    }

    /// The types of `category`.
    #[must_use]
    pub fn in_category(&self, category: &str) -> Vec<Arc<dyn NotificationType>> {
        self.all()
            .into_iter()
            .filter(|kind| kind.category() == category)
            .collect()
    }

    /// Every type's definition.
    #[must_use]
    pub fn definitions(&self) -> Vec<TypeDefinition> {
        self.all()
            .iter()
            .map(|kind| TypeDefinition::of(kind.as_ref()))
            .collect()
    }

    /// Types by key.
    #[must_use]
    pub fn by_key(&self) -> HashMap<String, Arc<dyn NotificationType>> {
        self.all()
            .into_iter()
            .map(|kind| (kind.key().to_owned(), kind))
            .collect()
    }
}

/// The collapsing window of `kind`, or `None` (fails for one above a day or unreadable).
pub(crate) fn window_of(kind: &dyn NotificationType) -> Result<Option<Duration>> {
    let Some(window) = kind.window() else { return Ok(None) };
    match Duration::lenient(&window) {
        Some(duration) if duration.total_seconds() <= MAX_WINDOW_SECONDS => Ok(Some(duration)),
        _ => Err(invalid(kind.key(), TypeProblem::Window)),
    }
}

/// The mail strategy of `kind`: urgent always leads.
pub(crate) fn strategy_of(kind: &dyn NotificationType, config: &NotificationsConfig) -> MailStrategy {
    if kind.priority() == Priority::Urgent {
        MailStrategy::Leading
    } else {
        kind.mail_strategy().unwrap_or(config.mail_strategy)
    }
}

fn invalid(key: &str, problem: TypeProblem) -> NotificationsError {
    NotificationsError::InvalidType {
        kind: key.to_owned(),
        problem,
        category: None,
    }
}

fn validate(kind: &dyn NotificationType) -> Result<()> {
    let key = kind.key();
    if !valid_key(key) {
        return Err(invalid(key, TypeProblem::Key));
    }
    let category = kind.category();
    if !valid_key(&category) {
        return Err(NotificationsError::InvalidType {
            kind: key.to_owned(),
            problem: TypeProblem::Category,
            category: Some(category),
        });
    }
    if kind.digestible() && kind.priority() != Priority::Low {
        return Err(invalid(key, TypeProblem::Digestible));
    }
    window_of(kind)?;
    if kind.channels().is_empty() {
        return Err(invalid(key, TypeProblem::Channels));
    }
    if kind.subject().is_some_and(str::is_empty) {
        return Err(invalid(key, TypeProblem::Subject));
    }
    crate::reminders::validate_rules(kind)
}
