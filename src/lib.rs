//! Typed notifications for Laravel Rust: an inbox, mail de-duplication and folding, quiet hours,
//! digests, reminders with escalation, and per-user preferences.
//!
//! The public API comes in three layers that run the same code:
//!
//! - [`notifications()`]: the facade stand-in, resolving the [`NotificationsApi`] contract from
//!   the container (a test can swap in [`NotificationsFake`]);
//! - [`NotificationsManager`]: the contract's implementation, for dependency injection;
//! - [`actions`]: the use cases themselves.
//!
//! Register [`NotificationsServiceProvider`] with the host models that receive notifications:
//!
//! ```ignore
//! Application::configure().with_providers(|providers| {
//!     providers.add(OptionsServiceProvider::new());
//!     providers.add(
//!         NotificationsServiceProvider::new()
//!             .model::<User>()
//!             .kind(TypeBuilder::new("tasks.assigned").title(|_| "Task assigned".to_owned()).make()),
//!     );
//! });
//! ```

use laravel::container::Inject;

pub mod actions;
mod channel;
mod commands;
pub mod config;
mod contract;
pub mod data;
pub mod delivery;
mod digests;
pub mod enums;
pub mod error;
pub mod events;
mod fake;
mod handles;
pub mod host;
pub mod http;
mod inbox;
pub mod jobs;
mod key_types;
pub mod keys;
mod listeners;
pub mod mail;
mod maintenance;
mod manager;
pub mod models;
pub mod preferences;
mod provider;
pub mod recipients;
mod remind;
pub mod reminders;
pub mod resources;
mod sending;
pub mod time;
mod traits;
pub mod types;

pub use channel::Inbox;
pub use config::NotificationsConfig;
pub use contract::NotificationsApi;
pub use data::{InboxMessage, RecipientOutcome, SendNotification, SendResult};
pub use enums::{Channel, DigestFrequency, MailStrategy, NotificationOperation, Priority};
pub use error::NotificationsError;
pub use fake::{NotificationsFake, RecordedOperation};
pub use handles::{ForSubject, InboxHandle, PreferencesHandle, about, inbox, preferences, unsubscribe_url};
pub use host::{Context, Host, NotificationModel};
pub use inbox::{ContextCount, InboxCounts, InboxCursorPage, InboxFilter, InboxStatus};
pub use key_types::{
    ContextKey, HostKey, HostModelKey, NotificationId, SubjectKey, context_key_type, host_key_type, primary_key_type,
    subject_key_type,
};
pub use manager::NotificationsManager;
/// `#[async_trait]`, for implementing [`types::NotificationType`] and the resolver traits.
pub use package_toolkit_for_rust_laravel::async_trait;
/// The soft-delete hook every [`NotificationModel`] implements (`impl SoftDeletable for User {}`).
pub use package_toolkit_for_rust_laravel::database::SoftDeletable;
/// Host references, as the API takes them.
pub use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey, RenderReference};
pub use provider::NotificationsServiceProvider;
pub use recipients::Recipients;
pub use reminders::Reminder;
pub use traits::{NotificationSubject, ReceivesNotifications};
pub use types::{NotificationPayload, NotificationType, TypeBuilder};

/// The translation namespace: `notifications::mail.greeting`.
pub const NAMESPACE: &str = "notifications";

/// The package's API, as registered in the container: the manager, or a fake in tests.
///
/// # Errors
///
/// [`NoApplication`](package_toolkit_for_rust_laravel::app::NoApplication) outside an
/// application, or an error before the provider registered.
pub async fn notifications() -> laravel::Result<Inject<dyn NotificationsApi>> {
    package_toolkit_for_rust_laravel::app::resolve::<dyn NotificationsApi>().await
}

/// The current moment on whole seconds (the framework clock, so a test's travel applies): the
/// PHP twin stores seconds, and comparisons against stored values must agree.
pub(crate) fn now() -> laravel::time::Timestamp {
    let now = laravel::now().timestamp();
    laravel::time::Timestamp::from_second(now.as_second()).unwrap_or(now)
}
