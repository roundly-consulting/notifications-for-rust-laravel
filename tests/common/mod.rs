//! Host fixtures: `User` (recipients and actors, morph `User` like the PHP fixtures' basename),
//! `Task` (a subject with an anchor and an owner) and `Team` (a context and a group), the test
//! types, and the test application.

#![allow(dead_code, missing_docs, clippy::missing_panics_doc)]

use laravel::auth::Authenticatable;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{create, model};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use notifications_for_rust_laravel::reminders::ReminderRule;
use notifications_for_rust_laravel::{
    Channel, Context, ContextKey, HostKey, MailStrategy, NotificationModel, NotificationSubject,
    NotificationsServiceProvider, Priority, ReceivesNotifications, Recipients, Reminder, SubjectKey, TypeBuilder,
    async_trait,
};
use options_for_rust_laravel::OptionsServiceProvider;
use package_toolkit_for_rust_laravel::database::SoftDeletable;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;

laravel::db::migrations!(pub fn fixture_migrations = "tests/migrations");

pub const DIR: &str = env!("CARGO_MANIFEST_DIR");

// The fixtures' keys follow the build's key axes, so the suite runs in every key-type build.
#[model(table = "users", morph = "User")]
pub struct User {
    pub id: HostKey,
    pub name: Option<String>,
    pub email: Option<String>,
    pub locale: Option<String>,
    pub timezone: Option<String>,
    pub team_id: Option<ContextKey>,
    pub role: Option<String>,
}

#[async_trait]
impl NotificationModel for User {
    fn preferred_locale(&self) -> Option<String> {
        self.locale.clone()
    }

    fn notification_timezone(&self) -> Option<String> {
        self.timezone.clone()
    }
}

impl ReceivesNotifications for User {}

/// Soft-deleted, as a PHP model with `SoftDeletes`; the model doesn't map the column.
impl SoftDeletable for User {
    const DELETED_AT: Option<&'static str> = Some("deleted_at");
}

/// Trashes `user` (sets `deleted_at`), as PHP's `SoftDeletes::delete` does.
pub async fn trash(user: &User) -> laravel::Result<()> {
    laravel::db::table("users")
        .filter(laravel::db::col("id").eq(user.id))
        .update(laravel::db::values! { deleted_at: laravel::now().timestamp() })
        .await?;
    Ok(())
}

impl Authenticatable for User {
    type Id = HostKey;

    fn auth_id(&self) -> HostKey {
        self.id
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

#[model(table = "tasks", morph = "Task")]
pub struct Task {
    pub id: SubjectKey,
    pub title: String,
    pub owner_id: Option<HostKey>,
    pub due_at: Option<Timestamp>,
    pub starts_on: Option<String>,
    pub deleted_at: Option<Timestamp>,
}

#[async_trait]
impl NotificationModel for Task {
    fn notification_context_label(&self) -> Option<String> {
        Some(format!("Task {}", self.title))
    }

    async fn notification_owner(&self, relation: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        if relation == Some("nobody") {
            return Ok(None);
        }
        Ok(Some(self.owner_id.map_or_default(|id| vec![ModelRef::new("User", id)])))
    }
}

impl NotificationSubject for Task {}

impl SoftDeletable for Task {
    const DELETED_AT: Option<&'static str> = Some("deleted_at");
}

#[model(table = "teams", morph = "Team")]
pub struct Team {
    pub id: ContextKey,
    pub name: String,
}

impl SoftDeletable for Team {}

#[async_trait]
impl NotificationModel for Team {
    async fn notification_members(&self, role: Option<&str>) -> laravel::Result<Option<Vec<ModelRef>>> {
        let mut query = User::query().filter(User::team_id.eq(self.id));
        if let Some(role) = role {
            query = query.filter(User::role.eq(role.to_owned()));
        }
        Ok(Some(query.get().await?.iter().map(r).collect()))
    }
}

pub fn r<M>(model: &M) -> ModelRef
where
    M: laravel::model::Model,
    M::Key: Into<package_toolkit_for_rust_laravel::reference::RefKey>,
{
    ModelRef::of(model)
}

fn data_str(payload: &notifications_for_rust_laravel::NotificationPayload, key: &str) -> String {
    payload.data_str(key).unwrap_or_default()
}

/// The PHP fixtures' type.
pub fn golden() -> TypeBuilder {
    TypeBuilder::new("golden.task_assigned")
        .category("tasks")
        .label("Task assigned", Some("When a task is assigned to you."))
        .channels([Channel::Inbox, Channel::Mail])
        .opt_in(Channel::Mail)
        .priority(Priority::Normal)
        .title(|payload| {
            format!(
                "Task {} assigned",
                payload.data_str("task").unwrap_or_else(|| "?".to_owned())
            )
        })
        .body(|payload| payload.data_str("note").map(|note| format!("Note: {note}")))
        .url(|payload| Some(format!("https://app.test/tasks/{}", data_str(payload, "task"))))
}

/// A subject type: tasks, mail on, a day before `due_at`, readable by everyone but `Blocked`.
pub fn due_rule() -> ReminderRule {
    Reminder::before("due_at", ["P1D"])
}

pub fn task_due() -> TypeBuilder {
    TypeBuilder::new("tasks.due")
        .category("tasks")
        .channels([Channel::Inbox, Channel::Mail])
        .subject_morph("Task", false)
        .title(|payload| format!("Task due: {}", data_str(payload, "title")))
        .url(|_| Some("https://app.test/tasks".to_owned()))
        .access(|recipient, _| recipient.name().as_deref() != Some("Blocked"))
        .reminders([due_rule().to(Recipients::owner(None))])
}

/// A collapsing type with a window.
pub fn comment() -> TypeBuilder {
    TypeBuilder::new("tasks.commented")
        .category("tasks")
        .channels([Channel::Inbox, Channel::Mail])
        .subject_morph("Task", false)
        .window(Some("PT10M"))
        .mail_strategy(MailStrategy::Trailing)
        .title(|payload| format!("New comments ({})", payload.count))
        .access(|_, _| true)
}

/// A mandatory, urgent type.
pub fn security() -> TypeBuilder {
    TypeBuilder::new("security.login")
        .category("security")
        .channels([Channel::Inbox, Channel::Mail])
        .mandatory(true)
        .priority(Priority::Urgent)
        .title(|_| "New sign-in".to_owned())
}

/// A digestible, low-priority type.
pub fn weekly() -> TypeBuilder {
    TypeBuilder::new("news.update")
        .category("news")
        .channels([Channel::Inbox, Channel::Mail])
        .priority(Priority::Low)
        .digestible(true)
        .title(|payload| format!("Update {}", data_str(payload, "n")))
        .url(|_| Some("https://app.test/news".to_owned()))
}

/// An inbox-only type with context.
pub fn inbox_only() -> TypeBuilder {
    TypeBuilder::new("team.joined")
        .category("team")
        .channels([Channel::Inbox])
        .context(|_| Some(Context::key("board-3")))
        .title(|_| "Joined".to_owned())
}

pub fn provider() -> NotificationsServiceProvider {
    NotificationsServiceProvider::new()
        .model::<User>()
        .model::<Team>()
        .reminder_subject::<Task>()
        .kind(golden().make())
        .kind(task_due().make())
        .kind(comment().make())
        .kind(security().make())
        .kind(weekly().make())
        .kind(inbox_only().make())
}

/// The database (in-memory SQLite unless the CI leg says otherwise), and `envs`.
pub fn environment(envs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all = vec![
        (
            "DB_CONNECTION".to_owned(),
            std::env::var("DB_CONNECTION").unwrap_or_else(|_| "sqlite".to_owned()),
        ),
        (
            "DATABASE_URL".to_owned(),
            std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".to_owned()),
        ),
        ("QUEUE_CONNECTION".to_owned(), "sync".to_owned()),
        // The key types this build stores (the features pick them).
        (
            "NOTIFICATIONS_KEY_TYPE".to_owned(),
            notifications_for_rust_laravel::host_key_type().to_owned(),
        ),
        (
            "NOTIFICATIONS_SUBJECT_KEY_TYPE".to_owned(),
            notifications_for_rust_laravel::subject_key_type().to_owned(),
        ),
        (
            "NOTIFICATIONS_CONTEXT_KEY_TYPE".to_owned(),
            notifications_for_rust_laravel::context_key_type().to_owned(),
        ),
        (
            "NOTIFICATIONS_PRIMARY_KEY_TYPE".to_owned(),
            notifications_for_rust_laravel::primary_key_type().to_owned(),
        ),
        (
            "OPTIONS_KEY_TYPE".to_owned(),
            notifications_for_rust_laravel::host_key_type().to_owned(),
        ),
        ("APP_URL".to_owned(), "https://app.test".to_owned()),
        (
            "APP_KEY".to_owned(),
            "base64:a2tra2tra2tra2tra2tra2tra2tra2tra2tra2tra2s=".to_owned(),
        ),
    ];
    all.extend(envs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())));
    all
}

pub fn configure_with(provider: NotificationsServiceProvider, envs: &[(&str, &str)]) -> ApplicationBuilder {
    testing_for_rust_laravel::app::configure(DIR, OptionsServiceProvider::new())
        .with_providers(|providers| {
            providers.add(provider);
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                notifications_for_rust_laravel::http::routes::<User>(route);
                notifications_for_rust_laravel::http::unsubscribe_routes(route);
            });
        })
        .with_envs(environment(envs))
        .with_migrations(fixture_migrations())
        .refresh_database()
}

pub fn configure() -> ApplicationBuilder {
    configure_with(provider(), &[])
}

pub fn create() -> Application {
    configure().create()
}

pub fn create_with(envs: &[(&str, &str)]) -> Application {
    configure_with(provider(), envs).create()
}

pub async fn user(name: &str) -> laravel::Result<User> {
    create!(User {
        name: Some(name.to_owned()),
        email: Some(format!("{}@example.test", name.to_lowercase()))
    })
    .await
}

pub async fn user_in(name: &str, team: ContextKey, role: &str) -> laravel::Result<User> {
    create!(User {
        name: Some(name.to_owned()),
        email: Some(format!("{}@example.test", name.to_lowercase())),
        team_id: Some(team),
        role: Some(role.to_owned()),
    })
    .await
}

pub async fn task(title: &str, owner: Option<&User>, due_at: Option<Timestamp>) -> laravel::Result<Task> {
    create!(Task {
        title: title.to_owned(),
        owner_id: owner.map(|owner| owner.id),
        due_at: due_at
    })
    .await
}

pub async fn team(name: &str) -> laravel::Result<Team> {
    create!(Team { name: name.to_owned() }).await
}

pub fn on_sqlite() -> bool {
    std::env::var("DB_CONNECTION").map_or(true, |connection| connection == "sqlite")
}

/// JSON as PHP's `JSON_PRETTY_PRINT` writes it (four spaces, slashes and unicode escaped like
/// PHP's defaults), with the trailing newline.
pub fn php_json(value: &Value) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(value, &mut serializer).expect("serializes");
    String::from_utf8(out).expect("utf-8") + "\n"
}

/// A whole-second instant (`2026-03-28 06:00:00` UTC).
pub fn at(value: &str) -> Timestamp {
    notifications_for_rust_laravel::time::parse_utc(value).expect("a UTC time")
}

/// Records the SQL of every read from now on, for query-shape checks.
pub fn record_reads() -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    let reads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&reads);
    laravel::db::listen(move |query| {
        if query.read {
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(query.sql.replace(['`', '"'], ""));
        }
    });
    reads
}

/// The `n`th package row key of this build's type, for calls on rows that may not exist.
#[must_use]
pub fn item(n: u8) -> notifications_for_rust_laravel::NotificationId {
    #[cfg(primary_ids = "bigint")]
    {
        i64::from(n)
    }
    #[cfg(primary_ids = "uuid")]
    {
        laravel::str::Uuid::from_u128(u128::from(n))
    }
    #[cfg(primary_ids = "ulid")]
    {
        laravel::str::Ulid::from(::ulid::Ulid::from(u128::from(n)))
    }
}
