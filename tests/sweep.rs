//! Fleet sweep pins: no panic outside an application, canonical host keys, and the default access
//! check through a subject's policy (PHP `notifications.access.ability`).

#![allow(missing_docs)]

mod common;

use common::{Task, User, r};
use laravel::auth::policy;
use laravel::testing::prelude::*;
use notifications_for_rust_laravel::enums::InboxOutcome;
use notifications_for_rust_laravel::host::int_key;
use notifications_for_rust_laravel::{
    Channel, ModelRef, NotificationsError, RefKey, SendNotification, TypeBuilder, notifications,
};
use package_toolkit_for_rust_laravel::app::NoApplication;

pub struct TaskPolicy;

#[policy]
impl TaskPolicy {
    pub fn view(user: &User, task: &Task) -> bool {
        user.name.as_deref() != Some("Blocked") && task.title != "Secret"
    }
}

/// A type about a task with no access check of its own.
fn watched() -> TypeBuilder {
    TypeBuilder::new("tasks.watched")
        .category("tasks")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .title(|_| "Watched".to_owned())
}

fn create_with_policy() -> Application {
    common::configure_with(
        common::provider()
            .kind(watched().make())
            .policy::<User, Task, _, _>(TaskPolicy::view),
        &[],
    )
    .create()
}

fn create_without_policy() -> Application {
    common::configure_with(common::provider().kind(watched().make()), &[]).create()
}

#[tokio::test]
async fn the_helper_is_an_error_outside_an_application() {
    let error = notifications().await.err().unwrap_or_else(|| panic!("resolved"));
    assert_eq!(error.status(), 500);
    assert!(error.downcast_ref::<NoApplication>().is_some());
}

#[test]
fn only_canonical_string_keys_name_a_row() {
    assert_eq!(int_key(&RefKey::from("5")), Some(5));
    assert_eq!(int_key(&RefKey::Int(5)), Some(5));
    for spelling in ["05", "+5", " 5", "-5", "5 "] {
        assert_eq!(int_key(&RefKey::from(spelling)), None, "{spelling}");
    }
    assert_eq!(ModelRef::new("User", "7").int_key(), Some(7));
}

#[laravel::test(app = create_with_policy)]
async fn the_subject_policy_decides_access(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let blocked = common::user("Blocked").await?;
    let task = common::task("Open", None, None).await?;
    let secret = common::task("Secret", None, None).await?;
    let api = notifications().await?;

    let result = api
        .send(SendNotification::new("tasks.watched", r(&ann)).about(r(&task)))
        .await?;
    assert_eq!(result.recipients(), vec![r(&ann)]);

    let result = api
        .send(SendNotification::new("tasks.watched", r(&blocked)).about(r(&task)))
        .await?;
    assert_eq!(result.inbox(InboxOutcome::NoAccess).len(), 1);

    let result = api
        .send(SendNotification::new("tasks.watched", r(&ann)).about(r(&secret)))
        .await?;
    assert_eq!(result.inbox(InboxOutcome::NoAccess).len(), 1);
    Ok(())
}

#[laravel::test(app = create_with_policy)]
async fn a_recipient_model_the_policy_does_not_take_is_denied(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let team = common::team("Ops").await?;
    let task = common::task("Open", None, None).await?;
    let sent = notifications()
        .await?
        .send(SendNotification::new("tasks.watched", r(&team)).about(r(&task)))
        .await;
    // A team keyed unlike the users can't be a recipient at all (a context-keys feature).
    if notifications_for_rust_laravel::context_key_type() != notifications_for_rust_laravel::host_key_type() {
        assert!(
            matches!(sent, Err(NotificationsError::InvalidConfiguration(_))),
            "{sent:?}"
        );
        return Ok(());
    }
    assert_eq!(sent?.inbox(InboxOutcome::NoAccess).len(), 1);
    Ok(())
}

#[laravel::test(app = create_without_policy)]
async fn without_a_policy_the_send_fails_loud(app: Application) -> laravel::Result<()> {
    let ann = common::user("Ann").await?;
    let task = common::task("Open", None, None).await?;
    let error = notifications()
        .await?
        .send(SendNotification::new("tasks.watched", r(&ann)).about(r(&task)))
        .await;
    assert!(
        matches!(error, Err(NotificationsError::MissingAccessCheck { .. })),
        "{error:?}"
    );
    app.command("notifications:doctor")
        .await
        .assert_error_output_contains("Type [tasks.watched]: Task has no policy registered");
    Ok(())
}

#[laravel::test(app = create_with_policy)]
async fn the_doctor_is_quiet_once_a_policy_is_registered(app: Application) -> laravel::Result<()> {
    app.command("notifications:doctor")
        .await
        .assert_error_output_missing("Type [tasks.watched]")
        .assert_output_missing("Type [tasks.watched]");
    Ok(())
}
