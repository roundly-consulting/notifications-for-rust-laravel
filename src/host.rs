//! Host models: the trait a host implements on its users, subjects, contexts and groups, and the
//! registry the package loads them through by morph name (PHP loads any Eloquent class).

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use futures_util::future::BoxFuture;
use laravel::auth::{Ability, Authorizable};
use laravel::model::Model;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::database::{self, SoftDeletable, query};
use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey};
use serde::Serialize;
use serde_json::Value;

use crate::error::{NotificationsError, Result};
use crate::key_types::HostModelKey;

/// A host model the package notifies, notifies about, groups by or reads members from. Every
/// method has a default; override the ones your model has (the PHP twin's capability
/// interfaces: `HasLocalePreference`, `HasNotificationTimezone`, `HasNotificationContext`,
/// `HasNotificationOwner`, `ProvidesNotificationRecipients`).
///
/// Register each model with `NotificationsServiceProvider::new().model::<User>()`. Say whether it
/// is soft-deleted with [`SoftDeletable`] (`impl SoftDeletable for User {}`, or its `DELETED_AT`
/// column), so a trashed row is hidden where PHP's `SoftDeletes` scope hides it.
#[async_trait]
pub trait NotificationModel:
    Model<Key: HostModelKey> + SoftDeletable + Serialize + Clone + fmt::Debug + Send + Sync + 'static
{
    /// The name a mail greets (default: the `name` attribute).
    fn notification_name(&self) -> Option<String> {
        attribute_string(&attributes_of(self), "name")
    }

    /// The mail address (default: the `email` attribute).
    fn notification_email(&self) -> Option<String> {
        attribute_string(&attributes_of(self), "email")
    }

    /// The locale mail renders in (PHP `HasLocalePreference::preferredLocale`).
    fn preferred_locale(&self) -> Option<String> {
        None
    }

    /// The timezone for quiet hours and digests (PHP `HasNotificationTimezone`). Default: none,
    /// so the stored preference, the configured attribute or the app timezone applies.
    fn notification_timezone(&self) -> Option<String> {
        None
    }

    /// The label of this model as a notification context (PHP `HasNotificationContext`).
    fn notification_context_label(&self) -> Option<String> {
        None
    }

    /// The models that own this subject, for `Recipients::owner(relation)` (PHP
    /// `HasNotificationOwner` or the named relation). `None` when the subject names no owner,
    /// which fails the send with [`NotificationsError::NoOwner`]; `Some(vec![])` when it has
    /// none right now.
    async fn notification_owner(&self, relation: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        let _ = relation;
        Ok(None)
    }

    /// The members of this group, optionally of one role (PHP `ProvidesNotificationRecipients`).
    /// `None` when the model is not a group.
    async fn notification_members(&self, role: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        let _ = role;
        Ok(None)
    }
}

fn attributes_of<M: Serialize>(model: &M) -> Value {
    serde_json::to_value(model).unwrap_or(Value::Null)
}

fn attribute_string(attributes: &Value, name: &str) -> Option<String> {
    attributes.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// A loaded host model, whatever its type.
#[async_trait]
pub trait HostModel: Send + Sync + fmt::Debug {
    /// Its reference (`{type: morph, id}`).
    fn reference(&self) -> ModelRef;
    /// Its attributes, as JSON.
    fn attributes(&self) -> Value;
    /// The name a mail greets.
    fn name(&self) -> Option<String>;
    /// Its mail address.
    fn email(&self) -> Option<String>;
    /// Its preferred locale.
    fn locale(&self) -> Option<String>;
    /// Its own timezone.
    fn timezone(&self) -> Option<String>;
    /// Its label as a context.
    fn context_label(&self) -> Option<String>;
    /// Its owners (`None`: it names none).
    async fn owner(&self, relation: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>>;
    /// Its members.
    async fn members(&self, role: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>>;
    /// Whether it is soft deleted (its [`SoftDeletable::DELETED_AT`] column is set).
    fn trashed(&self) -> bool;
    /// The model itself, for downcasting.
    fn as_any(&self) -> &dyn Any;
}

/// A loaded host model behind a pointer.
pub type Host = Arc<dyn HostModel>;

#[derive(Debug)]
struct Loaded<M>(M);

#[async_trait]
impl<M: NotificationModel> HostModel for Loaded<M> {
    fn reference(&self) -> ModelRef {
        ModelRef::of(&self.0)
    }

    fn attributes(&self) -> Value {
        attributes_of(&self.0)
    }

    fn name(&self) -> Option<String> {
        self.0.notification_name()
    }

    fn email(&self) -> Option<String> {
        self.0.notification_email()
    }

    fn locale(&self) -> Option<String> {
        self.0.preferred_locale()
    }

    fn timezone(&self) -> Option<String> {
        self.0.notification_timezone()
    }

    fn context_label(&self) -> Option<String> {
        self.0.notification_context_label()
    }

    async fn owner(&self, relation: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        self.0.notification_owner(relation).await
    }

    async fn members(&self, role: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        self.0.notification_members(role).await
    }

    fn trashed(&self) -> bool {
        database::is_trashed(&self.0)
    }

    fn as_any(&self) -> &dyn Any {
        &self.0
    }
}

/// Wraps `model` as a [`Host`].
pub fn host<M: NotificationModel>(model: M) -> Host {
    Arc::new(Loaded(model))
}

/// The model inside `host`, when it is an `M`.
pub fn downcast<M: NotificationModel>(host: &Host) -> Option<&M> {
    host.as_any().downcast_ref::<M>()
}

/// `morph:id`, the identity keys and locks are built from (PHP `ModelRefs::identity`).
#[must_use]
pub fn identity(reference: &ModelRef) -> String {
    format!("{}:{}", reference.kind, reference.id)
}

/// The bigint key of a reference: integers, and canonical integer strings (`"5"`, never `"05"`).
/// Keys of the configured types are read with [`crate::HostModelKey::from_ref`].
#[must_use]
pub fn int_key(key: &RefKey) -> Option<i64> {
    key.as_int()
}

/// The row with this key; with `live`, only when it isn't trashed.
type Loader = Arc<dyn Fn(RefKey, bool) -> BoxFuture<'static, laravel::Result<Option<Host>>> + Send + Sync>;

/// The registered host models, by morph name.
#[derive(Clone, Default)]
pub struct HostModels {
    loaders: Arc<RwLock<HashMap<String, Loader>>>,
    listers: Arc<RwLock<HashMap<String, Lister>>>,
    batches: Arc<RwLock<HashMap<String, Batch>>>,
    policies: Arc<RwLock<HashMap<String, HashMap<String, Policy>>>>,
}

/// A subject's policy ability for one recipient model: `None` when the models aren't the
/// registered types.
type Policy = Arc<dyn Fn(&Host, &Host) -> Option<BoxFuture<'static, laravel::Result<bool>>> + Send + Sync>;

/// What the default access check finds for a recipient and a subject (PHP `Gate::forUser()->inspect()`).
pub(crate) enum PolicyVerdict {
    /// The subject's policy ability decided.
    Decided(bool),
    /// The subject has a policy, but none for this recipient's model: denied, like a Gate whose
    /// policy method doesn't take this user type.
    OtherRecipient,
    /// The subject has no policy at all.
    Missing,
}

/// A page of rows after a key (keyset order), at most `limit`.
type Lister = Arc<dyn Fn(Option<RefKey>, u64) -> BoxFuture<'static, laravel::Result<Vec<Host>>> + Send + Sync>;

/// The rows with these keys, in one query.
type Batch = Arc<dyn Fn(Vec<RefKey>) -> BoxFuture<'static, laravel::Result<Vec<Host>>> + Send + Sync>;

/// Rows read per page by [`HostModels::all`] and the backfill (PHP `chunkById(200)`).
pub(crate) const PAGE: u64 = 200;

/// Keys bound per batch load, well under every driver's parameter limit.
const BATCH: usize = 1_000;

impl fmt::Debug for HostModels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let loaders = self.loaders.read().unwrap_or_else(PoisonError::into_inner);
        let mut morphs: Vec<&String> = loaders.keys().collect();
        morphs.sort();
        formatter
            .debug_struct("HostModels")
            .field("morphs", &morphs)
            .finish_non_exhaustive()
    }
}

impl HostModels {
    /// Registers `ability` as the access check of subject `S` for recipient `U`: the PHP default
    /// `canAccess` (the Gate ability `notifications.access.ability` on the subject).
    pub fn register_policy<U, S, A, M>(&self, ability: A)
    where
        U: NotificationModel + Authorizable,
        S: NotificationModel,
        A: for<'a> Ability<U, &'a S, M> + 'static,
        M: 'static,
    {
        let policy: Policy = Arc::new(move |recipient: &Host, subject: &Host| {
            let recipient = downcast::<U>(recipient)?.clone();
            let subject = downcast::<S>(subject)?.clone();
            Some(Box::pin(async move { recipient.can(ability, &subject).await }))
        });
        self.policies
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(S::META.morph.to_owned())
            .or_default()
            .insert(U::META.morph.to_owned(), policy);
    }

    /// Whether subject `morph` has a policy registered.
    #[must_use]
    pub fn has_policy(&self, morph: &str) -> bool {
        self.policies
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(morph)
    }

    /// Runs the subject's policy ability for `recipient`.
    pub(crate) async fn check_policy(&self, recipient: &Host, subject: &Host) -> Result<PolicyVerdict> {
        let check = {
            let policies = self.policies.read().unwrap_or_else(PoisonError::into_inner);
            let Some(by_recipient) = policies.get(&subject.reference().kind) else {
                return Ok(PolicyVerdict::Missing);
            };
            by_recipient
                .get(&recipient.reference().kind)
                .and_then(|policy| policy(recipient, subject))
        };
        match check {
            Some(check) => Ok(PolicyVerdict::Decided(check.await?)),
            None => Ok(PolicyVerdict::OtherRecipient),
        }
    }

    /// Registers `M` under its morph name.
    pub fn register<M: NotificationModel>(&self) {
        // Each model reads its own key type from the reference; another spelling names no row.
        let loader: Loader = Arc::new(|id, live| {
            Box::pin(async move {
                let Some(id) = M::Key::from_ref(&id) else {
                    return Ok(None);
                };
                let rows = if live {
                    database::query_without_trashed::<M>()
                } else {
                    query::<M>()
                };
                Ok(rows.filter(M::META.key.eq(id)).first().await?.map(host))
            })
        });
        self.loaders
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(M::META.morph.to_owned(), loader);
        let lister: Lister = Arc::new(|after, limit| {
            Box::pin(async move {
                let mut rows = query::<M>().order_by(M::META.key.asc()).limit(limit);
                if let Some(after) = after.as_ref().and_then(M::Key::from_ref) {
                    rows = rows.filter(M::META.key.gt(after));
                }
                Ok(rows.get().await?.into_iter().map(host).collect())
            })
        });
        let batch: Batch = Arc::new(|ids| {
            Box::pin(async move {
                let ids: Vec<M::Key> = ids.iter().filter_map(M::Key::from_ref).collect();
                Ok(query::<M>()
                    .filter(M::META.key.is_in(ids))
                    .get()
                    .await?
                    .into_iter()
                    .map(host)
                    .collect())
            })
        });
        self.batches
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(M::META.morph.to_owned(), batch);
        self.listers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(M::META.morph.to_owned(), lister);
    }

    /// Every row of the model registered under `morph`, read a page at a time.
    pub async fn all(&self, morph: &str) -> Result<Vec<Host>> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let page = self.page(morph, after, PAGE).await?;
            let Some(last) = page.last() else { break };
            after = Some(last.reference().id);
            let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= PAGE;
            all.extend(page);
            if !full {
                break;
            }
        }
        Ok(all)
    }

    /// Up to `limit` rows of the model registered under `morph`, by key, after the key `after`
    /// (a backfill walks its subjects this way).
    pub async fn page(&self, morph: &str, after: Option<RefKey>, limit: u64) -> Result<Vec<Host>> {
        let lister = self
            .listers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(morph)
            .cloned();
        let Some(lister) = lister else {
            return Ok(Vec::new());
        };
        let page = lister(after.clone(), limit).await.map_err(NotificationsError::from)?;
        // The cursor's own row again means the next page would repeat this one forever: ULIDs bind
        // lower case (PHP's `HasUlids`), and a table that still mixes in upper-case keys an older
        // build wrote doesn't sort by time under byte order.
        if let Some(after) = after
            && page.iter().any(|host| host.reference().id == after)
        {
            return Err(laravel::Error::msg(format!(
                "Paging [{morph}] stopped: the keys did not move past [{after}]. ULID keys must be stored lower case."
            ))
            .into());
        }
        Ok(page)
    }

    /// Loads every model `references` name, one query per morph and per 1,000 keys; unknown
    /// morphs, keys the model doesn't store and gone rows are left out. Keyed by [`identity`].
    pub async fn load_many(&self, references: &[ModelRef]) -> Result<HashMap<String, Host>> {
        let mut by_morph: HashMap<&str, Vec<RefKey>> = HashMap::new();
        for reference in references {
            by_morph
                .entry(reference.kind.as_str())
                .or_default()
                .push(reference.id.clone());
        }
        let mut loaded = HashMap::new();
        for (morph, mut ids) in by_morph {
            ids.sort();
            ids.dedup();
            let batch = self
                .batches
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(morph)
                .cloned();
            let Some(batch) = batch else { continue };
            for chunk in ids.chunks(BATCH) {
                for model in batch(chunk.to_vec()).await.map_err(NotificationsError::from)? {
                    loaded.insert(identity(&model.reference()), model);
                }
            }
        }
        Ok(loaded)
    }

    /// Whether `morph` is registered.
    #[must_use]
    pub fn has(&self, morph: &str) -> bool {
        self.loaders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(morph)
    }

    /// Every registered morph name, sorted.
    #[must_use]
    pub fn morphs(&self) -> Vec<String> {
        let mut morphs: Vec<String> = self
            .loaders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        morphs.sort();
        morphs
    }

    /// Loads the model `reference` names (trashed rows included), or `None` when the morph is
    /// unknown, the key isn't one the model stores or the row is gone. PHP's unscoped read
    /// (`newQueryWithoutScopes`, queue restoration).
    pub async fn load(&self, reference: &ModelRef) -> Result<Option<Host>> {
        self.load_scoped(reference, false).await
    }

    /// [`load`](Self::load), and `None` for a trashed row too ([`SoftDeletable`]): PHP's
    /// `ModelRefs::find` / `query()->find()` under `SoftDeletes`.
    pub async fn load_live(&self, reference: &ModelRef) -> Result<Option<Host>> {
        self.load_scoped(reference, true).await
    }

    async fn load_scoped(&self, reference: &ModelRef, live: bool) -> Result<Option<Host>> {
        let id = reference.id.clone();
        let loader = self
            .loaders
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&reference.kind)
            .cloned();
        match loader {
            Some(loader) => loader(id, live).await.map_err(NotificationsError::from),
            None => Ok(None),
        }
    }

    /// Loads `morph:id` from columns.
    pub async fn load_columns<K: Into<RefKey>>(&self, kind: Option<&str>, id: Option<K>) -> Result<Option<Host>> {
        match (kind, id) {
            (Some(kind), Some(id)) => self.load(&ModelRef::new(kind, id)).await,
            _ => Ok(None),
        }
    }

    /// The registry in the container, or an empty one outside an application.
    pub async fn current() -> Self {
        package_toolkit_for_rust_laravel::app::resolve::<Self>()
            .await
            .map_or_default(|models| (*models).clone())
    }
}

/// Whether a loaded model is soft deleted (its [`SoftDeletable::DELETED_AT`] column is set).
#[must_use]
pub fn is_trashed(model: &Host) -> bool {
    model.trashed()
}

/// A notification context: a model, a plain key, or both, with a label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ContextReference {
    /// The key items group by (`company:3`, `board-7`).
    pub key: String,
    /// The label shown with it (a snapshot).
    pub label: String,
    /// The model's morph name, for a model context.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The model's key, for a model context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<crate::ContextKey>,
}

/// What a send's context is given as (the PHP `Context|Model|string`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Context {
    /// A plain key, labelled by itself unless a label is given.
    Key {
        /// The key.
        key: String,
        /// The label.
        label: Option<String>,
    },
    /// A model, keyed `morph:id`, labelled by its `notification_context_label` unless given.
    Model {
        /// The model.
        model: ModelRef,
        /// The label.
        label: Option<String>,
    },
}

impl Context {
    /// A plain key.
    pub fn key(key: impl Into<String>) -> Self {
        Self::Key {
            key: key.into(),
            label: None,
        }
    }

    /// A model.
    #[must_use]
    pub fn of(model: ModelRef) -> Self {
        Self::Model { model, label: None }
    }

    /// With a label.
    #[must_use]
    pub fn labelled(self, label: impl Into<String>) -> Self {
        match self {
            Self::Key { key, .. } => Self::Key {
                key,
                label: Some(label.into()),
            },
            Self::Model { model, .. } => Self::Model {
                model,
                label: Some(label.into()),
            },
        }
    }
}

impl From<&str> for Context {
    fn from(key: &str) -> Self {
        Self::key(key)
    }
}

impl From<String> for Context {
    fn from(key: String) -> Self {
        Self::key(key)
    }
}

impl From<ModelRef> for Context {
    fn from(model: ModelRef) -> Self {
        Self::of(model)
    }
}

/// Resolves a context to its stored reference (PHP `Contexts::resolve`): a plain key has no
/// backslash and at most 191 bytes; a label keeps 250 characters.
pub(crate) async fn resolve_context(
    context: Option<&Context>,
    models: &HostModels,
) -> Result<Option<ContextReference>> {
    let Some(context) = context else { return Ok(None) };
    let limit = |label: String| label.chars().take(250).collect::<String>();
    Ok(Some(match context {
        Context::Key { key, label } => {
            if key.is_empty() || key.contains('\\') || key.len() > 191 {
                return Err(NotificationsError::InvalidContext);
            }
            ContextReference {
                key: key.clone(),
                label: limit(label.clone().unwrap_or_else(|| key.clone())),
                kind: None,
                id: None,
            }
        }
        Context::Model { model, label } => {
            // PHP `KeyTypes::assert($model, 'context')`.
            let id = crate::sending::context_key_of(model)?;
            let label = match label {
                Some(label) => label.clone(),
                None => match models.load(model).await? {
                    Some(loaded) => loaded
                        .context_label()
                        .or_else(|| loaded.name().filter(|name| !name.is_empty()))
                        .unwrap_or_else(|| format!("{} {id}", model.kind)),
                    None => format!("{} {id}", model.kind),
                },
            };
            ContextReference {
                key: identity(model),
                label: limit(label),
                kind: Some(model.kind.clone()),
                id: Some(id),
            }
        }
    }))
}

/// Loads `reference`, or fails with [`NotificationsError::InvalidRecipient`] when its morph is not
/// registered or the row is gone.
pub(crate) async fn require(reference: &ModelRef) -> Result<Host> {
    HostModels::current()
        .await
        .load(reference)
        .await?
        .ok_or_else(|| NotificationsError::InvalidRecipient {
            given: reference.kind.clone(),
        })
}
