//! Who a notification goes to: a spec resolved against the subject when it sends, stored as the
//! PHP twin's JSON when a reminder or escalation keeps it for later (`{"kind": "users", …}`).

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use crate::error::{NotificationsError, Result};
use crate::host::{Host, HostModels, identity};

/// Resolves recipients from a subject and stored arguments (PHP `RecipientResolver`), registered
/// under a name with `NotificationsServiceProvider::resolver(name, resolver)`.
#[async_trait]
pub trait RecipientResolver: Send + Sync + 'static {
    /// The recipients for `subject`.
    async fn resolve(&self, subject: Option<&Host>, args: &Map<String, Value>) -> laravel::Result<Vec<ModelRef>>;
}

/// Lists a group's members (PHP `ResolvesGroupMembers`). The default asks the group's
/// [`NotificationModel::notification_members`](crate::NotificationModel::notification_members);
/// bind another one in `with_services`.
#[async_trait]
pub trait ResolvesGroupMembers: Send + Sync + 'static {
    /// The members of `group`, optionally of one role.
    async fn members(&self, group: &Host, role: Option<&str>) -> Result<Vec<ModelRef>>;
}

/// The default group resolver.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContractGroupResolver;

#[async_trait]
impl ResolvesGroupMembers for ContractGroupResolver {
    async fn members(&self, group: &Host, role: Option<&str>) -> Result<Vec<ModelRef>> {
        group
            .members(role)
            .await?
            .ok_or_else(|| NotificationsError::UnresolvableRecipients {
                group: group.reference().kind,
            })
    }
}

/// The named resolvers.
#[derive(Clone, Default)]
pub struct Resolvers(pub(crate) Arc<std::sync::RwLock<std::collections::HashMap<String, Arc<dyn RecipientResolver>>>>);

impl fmt::Debug for Resolvers {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Resolvers")
    }
}

impl Resolvers {
    pub(crate) fn get(&self, name: &str) -> Option<Arc<dyn RecipientResolver>> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    pub(crate) fn insert(&self, name: String, resolver: Arc<dyn RecipientResolver>) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name, resolver);
    }
}

type Closure = Arc<dyn Fn(Option<Host>) -> BoxFuture<'static, laravel::Result<Vec<ModelRef>>> + Send + Sync>;

/// A recipient spec (PHP `Recipients::users|role|members|owner|using|merge`, or a closure).
#[derive(Clone)]
pub enum Recipients {
    /// These models.
    Users(Vec<ModelRef>),
    /// A group's members, optionally of one role.
    Group {
        /// The group (`None`: nobody, as a stored group that is gone).
        group: Option<ModelRef>,
        /// The role.
        role: Option<String>,
    },
    /// The subject's owner(s).
    Owner {
        /// The relation the subject reads its owner from.
        relation: Option<String>,
    },
    /// A named resolver with stored arguments.
    Using {
        /// The resolver's name.
        resolver: String,
        /// Its arguments (scalars and lists of them).
        args: Map<String, Value>,
    },
    /// A named resolver read back from storage: a name no resolver is registered under any more
    /// resolves to nobody, as PHP's `fromStored` drops a resolver class that is gone. Built by
    /// [`Recipients::from_stored`] only.
    #[doc(hidden)]
    StoredUsing {
        /// The resolver's name.
        resolver: String,
        /// Its arguments.
        args: Map<String, Value>,
    },
    /// Several specs, de-duplicated.
    Merge(Vec<Recipients>),
    /// A closure of the subject; never stored.
    Closure(Closure),
}

impl fmt::Debug for Recipients {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closure(_) => formatter.write_str("Recipients::Closure"),
            other => write!(formatter, "Recipients({})", other.to_stored().unwrap_or(Value::Null)),
        }
    }
}

impl PartialEq for Recipients {
    fn eq(&self, other: &Self) -> bool {
        match (self.to_stored(), other.to_stored()) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    }
}

impl Recipients {
    /// These users.
    pub fn users(users: impl IntoIterator<Item = ModelRef>) -> Self {
        Self::Users(users.into_iter().collect())
    }

    /// One user.
    #[must_use]
    pub fn user(user: ModelRef) -> Self {
        Self::Users(vec![user])
    }

    /// A group's members of one role.
    pub fn role(group: ModelRef, role: impl Into<String>) -> Self {
        Self::Group {
            group: Some(group),
            role: Some(role.into()),
        }
    }

    /// Every member of a group.
    #[must_use]
    pub fn members(group: ModelRef) -> Self {
        Self::Group {
            group: Some(group),
            role: None,
        }
    }

    /// The subject's owner, through `relation` when given.
    #[must_use]
    pub fn owner(relation: Option<&str>) -> Self {
        Self::Owner {
            relation: relation.map(str::to_owned),
        }
    }

    /// A registered resolver with arguments.
    pub fn using(resolver: impl Into<String>, args: Map<String, Value>) -> Self {
        Self::Using {
            resolver: resolver.into(),
            args,
        }
    }

    /// Several specs.
    pub fn merge(specs: impl IntoIterator<Item = Self>) -> Self {
        Self::Merge(specs.into_iter().collect())
    }

    /// Recipients computed from the subject at send time (never stored).
    pub fn resolve_with<F>(resolve: F) -> Self
    where
        F: Fn(Option<Host>) -> BoxFuture<'static, laravel::Result<Vec<ModelRef>>> + Send + Sync + 'static,
    {
        Self::Closure(Arc::new(resolve))
    }

    /// Whether the spec can be stored for later.
    #[must_use]
    pub fn storable(&self) -> bool {
        match self {
            Self::Closure(_) => false,
            Self::Merge(specs) => specs.iter().all(Self::storable),
            Self::Using { args, .. } | Self::StoredUsing { args, .. } => storable_args(&Value::Object(args.clone())),
            _ => true,
        }
    }

    /// The stored JSON (the PHP twin's shape).
    pub fn to_stored(&self) -> Result<Value> {
        Ok(match self {
            Self::Users(refs) => json!({"kind": "users", "refs": refs}),
            Self::Group { group, role } => json!({"kind": "group", "group": group, "role": role}),
            Self::Owner { relation } => json!({"kind": "owner", "relation": relation}),
            Self::Using { resolver, args } | Self::StoredUsing { resolver, args } => {
                if !storable_args(&Value::Object(args.clone())) {
                    return Err(NotificationsError::UnstorableResolver {
                        resolver: resolver.clone(),
                    });
                }
                json!({"kind": "using", "resolver": resolver, "args": args})
            }
            Self::Merge(specs) => json!({
                "kind": "merge",
                "specs": specs.iter().map(Self::to_stored).collect::<Result<Vec<_>>>()?,
            }),
            Self::Closure(_) => return Err(NotificationsError::UnstorableRecipients),
        })
    }

    /// The spec stored as `stored`; anything unreadable is nobody.
    #[must_use]
    pub fn from_stored(stored: &Value) -> Self {
        let reference = |value: &Value| serde_json::from_value::<ModelRef>(value.clone()).ok();
        match stored.get("kind").and_then(Value::as_str) {
            Some("users") => Self::Users(
                stored
                    .get("refs")
                    .and_then(Value::as_array)
                    .map_or_default(|refs| refs.iter().filter_map(reference).collect()),
            ),
            Some("group") => Self::Group {
                group: stored.get("group").and_then(reference),
                role: stored.get("role").and_then(Value::as_str).map(str::to_owned),
            },
            Some("owner") => Self::Owner {
                relation: stored.get("relation").and_then(Value::as_str).map(str::to_owned),
            },
            Some("using") => match (stored.get("resolver").and_then(Value::as_str), stored.get("args")) {
                (Some(resolver), Some(Value::Object(args))) => Self::StoredUsing {
                    resolver: resolver.to_owned(),
                    args: args.clone(),
                },
                (Some(resolver), Some(Value::Array(args))) if args.is_empty() => Self::StoredUsing {
                    resolver: resolver.to_owned(),
                    args: Map::new(),
                },
                _ => Self::Users(Vec::new()),
            },
            Some("merge") => Self::Merge(
                stored
                    .get("specs")
                    .and_then(Value::as_array)
                    .map_or_default(|specs| specs.iter().map(Self::from_stored).collect()),
            ),
            _ => Self::Users(Vec::new()),
        }
    }

    /// The references the spec names for `subject`, in order (not yet de-duplicated).
    pub(crate) fn resolve<'a>(
        &'a self,
        subject: Option<&'a Host>,
        models: &'a HostModels,
    ) -> BoxFuture<'a, Result<Vec<ModelRef>>> {
        Box::pin(async move {
            Ok(match self {
                Self::Users(refs) => refs.clone(),
                Self::Group { group, role } => {
                    let Some(group) = group else { return Ok(Vec::new()) };
                    let Some(group) = models.load(group).await? else {
                        return Ok(Vec::new());
                    };
                    let resolver = package_toolkit_for_rust_laravel::app::resolve::<dyn ResolvesGroupMembers>().await;
                    match resolver {
                        Ok(resolver) => resolver.members(&group, role.as_deref()).await?,
                        Err(_) => ContractGroupResolver.members(&group, role.as_deref()).await?,
                    }
                }
                Self::Owner { relation } => {
                    let subject = subject.ok_or(NotificationsError::NoOwnerSubject)?;
                    subject
                        .owner(relation.as_deref())
                        .await?
                        .ok_or_else(|| NotificationsError::NoOwner {
                            subject: subject.reference().kind,
                        })?
                }
                Self::Using { resolver, args } => match registered(resolver).await {
                    Some(found) => found.resolve(subject, args).await?,
                    None => {
                        return Err(NotificationsError::UnknownResolver {
                            resolver: resolver.clone(),
                        });
                    }
                },
                Self::StoredUsing { resolver, args } => match registered(resolver).await {
                    Some(found) => found.resolve(subject, args).await?,
                    None => Vec::new(),
                },
                Self::Merge(specs) => {
                    let mut all = Vec::new();
                    for spec in specs {
                        all.extend(spec.resolve(subject, models).await?);
                    }
                    all
                }
                Self::Closure(resolve) => resolve(subject.cloned()).await?,
            })
        })
    }
}

impl From<ModelRef> for Recipients {
    fn from(user: ModelRef) -> Self {
        Self::user(user)
    }
}

impl From<Vec<ModelRef>> for Recipients {
    fn from(users: Vec<ModelRef>) -> Self {
        Self::Users(users)
    }
}

/// The resolver registered under `name`.
async fn registered(name: &str) -> Option<Arc<dyn RecipientResolver>> {
    package_toolkit_for_rust_laravel::app::resolve::<Resolvers>()
        .await
        .ok()?
        .get(name)
}

fn storable_args(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().all(storable_args),
        Value::Array(list) => list.iter().all(storable_args),
        _ => true,
    }
}

/// Loads `references` once each, in order: unknown and gone models dropped, the actor dropped
/// unless the type notifies actors (PHP `RecipientList::normalise`).
pub(crate) async fn normalise(
    references: Vec<ModelRef>,
    actor: Option<&ModelRef>,
    notify_actor: bool,
    models: &HostModels,
) -> Result<Vec<Host>> {
    let actor = actor.filter(|_| !notify_actor).map(identity);
    if let Some(unknown) = references.iter().find(|reference| !models.has(&reference.kind)) {
        return Err(NotificationsError::InvalidRecipient {
            given: unknown.kind.clone(),
        });
    }
    // One query per morph and 1,000 keys, not one per recipient.
    let loaded_by_identity = models.load_many(&references).await?;
    let mut seen = HashSet::new();
    let mut recipients = Vec::new();
    for reference in references {
        // A recipient keyed unlike `key_type` fails the send, as PHP's `KeyTypes::assert` does.
        let id = crate::sending::key_of(&reference, "recipient")?;
        let Some(loaded) = loaded_by_identity
            .get(&identity(&ModelRef::new(reference.kind.clone(), id)))
            .cloned()
        else {
            continue;
        };
        let key = identity(&loaded.reference());
        if Some(&key) == actor.as_ref() || !seen.insert(key) {
            continue;
        }
        recipients.push(loaded);
    }
    Ok(recipients)
}
