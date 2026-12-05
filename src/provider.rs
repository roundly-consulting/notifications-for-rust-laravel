//! The service provider: config, translations, the API, the host models, the types, the named
//! recipient resolvers, the migrations, the commands and the subject lifecycle listeners.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use laravel::auth::{Ability, Authorizable};
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::embed::Embedded;
use laravel::foundation::ServiceProvider;
use package_toolkit_for_rust_laravel::{reference, translation};

use crate::config::NotificationsConfig;
use crate::error::NotificationsError;
use crate::host::{HostModels, NotificationModel};
use crate::recipients::{RecipientResolver, Resolvers};
use crate::types::{NotificationType, TypeRegistry};
use crate::{NAMESPACE, NotificationsApi, NotificationsManager, listeners};

laravel::db::migrations!(fn migrations = "database/migrations");

static LANG: Embedded = laravel::embed!("resources/lang");

type ModelHook = Arc<dyn Fn(&HostModels) + Send + Sync>;
type ListenerHook = Arc<dyn Fn(&mut Registrar) + Send + Sync>;

/// Registers the package. Name every host model the package loads (recipients, subjects,
/// actors, contexts, groups), the types, and any named recipient resolver:
///
/// ```ignore
/// providers.add(OptionsServiceProvider::new());
/// providers.add(
///     NotificationsServiceProvider::new()
///         .model::<User>()
///         .reminder_subject::<Task>()
///         .kind(TypeBuilder::new("tasks.assigned").title(|p| format!("Task {} assigned", p.data_str("task").unwrap_or_default())).make())
///         .resolver("on-call", OnCall),
/// );
/// ```
///
/// Preferences are stored through the options package, so register `OptionsServiceProvider` too.
#[derive(Clone, Default)]
pub struct NotificationsServiceProvider {
    models: Vec<ModelHook>,
    listeners: Vec<ListenerHook>,
    types: Vec<Arc<dyn NotificationType>>,
    resolvers: Vec<(String, Arc<dyn RecipientResolver>)>,
    problem: Arc<Mutex<Option<NotificationsError>>>,
}

impl fmt::Debug for NotificationsServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NotificationsServiceProvider")
            .field("models", &self.models.len())
            .field(
                "types",
                &self.types.iter().map(|kind| kind.key().to_owned()).collect::<Vec<_>>(),
            )
            .field(
                "resolvers",
                &self.resolvers.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl NotificationsServiceProvider {
    /// The provider, with nothing registered yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the host model `M` (a recipient, actor, context or group) under its morph name.
    #[must_use]
    pub fn model<M: NotificationModel>(mut self) -> Self {
        self.models.push(Arc::new(HostModels::register::<M>));
        self
    }

    /// Registers `M` as a subject: deleting or trashing one (an update that sets `deleted_at`)
    /// cancels its reminders and archives or deletes its items
    /// (`NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED`), like PHP's `IsNotificationSubject`.
    #[must_use]
    pub fn subject<M: NotificationModel>(mut self) -> Self {
        self = self.model::<M>();
        // Inside the host's transaction, like PHP's `deleted` hook: a failing cleanup rolls the
        // delete back instead of failing after the commit.
        self.listeners.push(Arc::new(|app: &mut Registrar| {
            app.events()
                .listen_at_dispatch(listeners::deleted::<M>)
                .listen_at_dispatch(listeners::trashed::<M>);
        }));
        self
    }

    /// Registers `M` as a subject with reminders: creating, restoring or moving an anchor
    /// re-syncs them (after the commit), like PHP's `HasNotificationReminders`.
    #[must_use]
    pub fn reminder_subject<M: NotificationModel>(mut self) -> Self {
        self = self.subject::<M>();
        self.listeners.push(Arc::new(|app: &mut Registrar| {
            app.events().listen(listeners::created::<M>);
            app.events().listen(listeners::updated::<M>);
        }));
        self
    }

    /// Registers `ability`, a `#[policy]` method taking the recipient `U` and the subject `S`, as
    /// the access check of every type about an `S` that doesn't write its own
    /// [`can_access`](NotificationType::can_access): the PHP default, the Gate ability
    /// `notifications.access.ability` (`view`) on the subject. Register `U` and `S` themselves
    /// with [`model`](Self::model) and [`subject`](Self::subject).
    ///
    /// ```ignore
    /// NotificationsServiceProvider::new()
    ///     .model::<User>()
    ///     .subject::<Task>()
    ///     .policy::<User, Task, _, _>(TaskPolicy::view)
    /// ```
    #[must_use]
    pub fn policy<U, S, A, M>(mut self, ability: A) -> Self
    where
        U: NotificationModel + Authorizable,
        S: NotificationModel,
        A: for<'a> Ability<U, &'a S, M> + 'static,
        M: 'static,
    {
        self.models.push(Arc::new(move |models: &HostModels| {
            models.register_policy::<U, S, A, M>(ability);
        }));
        self
    }

    /// Registers a type (a [`crate::TypeBuilder`]'s `make()`, or your own [`NotificationType`]).
    #[must_use]
    pub fn kind(mut self, kind: impl NotificationType) -> Self {
        self.types.push(Arc::new(kind));
        self
    }

    /// Registers the resolver `Recipients::using(name, …)` names.
    #[must_use]
    pub fn resolver(mut self, name: impl Into<String>, resolver: impl RecipientResolver) -> Self {
        self.resolvers.push((name.into(), Arc::new(resolver)));
        self
    }
}

impl ServiceProvider for NotificationsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        package_toolkit_for_rust_laravel::configure(config, env);
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        translation::register(NAMESPACE, &LANG);
        reference::register_default(app);
        app.instance_as(Arc::new(NotificationsManager) as Arc<dyn NotificationsApi>);
        let models = HostModels::default();
        for hook in &self.models {
            hook(&models);
        }
        app.instance(models);
        let types = TypeRegistry::default();
        for kind in &self.types {
            if let Err(problem) = types.register(Arc::clone(kind)) {
                let mut slot = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
                slot.get_or_insert(problem);
            }
        }
        app.instance(types);
        let resolvers = Resolvers::default();
        for (name, resolver) in &self.resolvers {
            resolvers.insert(name.clone(), Arc::clone(resolver));
        }
        app.instance(resolvers);
        for hook in &self.listeners {
            hook(app);
        }
        if app.config().section::<NotificationsConfig>().run_migrations {
            app.migrations().add(migrations());
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config().section::<NotificationsConfig>().clone();
        config.validate().map_err(NotificationsError::InvalidConfiguration)?;
        if let Some(problem) = self.problem.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return Err(problem.into());
        }
        TypeRegistry::current().await.boot()?;
        Ok(())
    }
}
