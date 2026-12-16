//! The README's usage example, run as written (the provider registration is the test app's).

mod common;

use laravel::model::{create, model};
use laravel::testing::prelude::*;
use notifications_for_rust_laravel::{
    Channel, NotificationModel, NotificationsServiceProvider, ReceivesNotifications, SendNotification, SoftDeletable,
    TypeBuilder, notifications,
};

use notifications_for_rust_laravel::ModelRef;

// The README's model; its key follows the build's key type (the README shows `i64`).
#[model(table = "users", morph = "User")]
struct User {
    id: notifications_for_rust_laravel::HostKey,
    name: Option<String>,
    email: Option<String>,
}

// The defaults read `name` and `email`; `ReceivesNotifications` adds `inbox()` and `preferences()`.
impl NotificationModel for User {}
impl ReceivesNotifications for User {}
impl SoftDeletable for User {} // or `const DELETED_AT` for a soft-deleted model

fn create() -> Application {
    let task_assigned = TypeBuilder::new("tasks.assigned")
        .category("tasks")
        .channels([Channel::Inbox, Channel::Mail])
        .title(|payload| format!("Task {} assigned", payload.data_str("task").unwrap_or_default()))
        .url(|payload| {
            payload
                .data_str("task")
                .map(|task| format!("https://app.test/tasks/{task}"))
        });
    common::configure_with(
        NotificationsServiceProvider::new()
            .model::<User>()
            .kind(task_assigned.make()),
        &[],
    )
    .create()
}

#[laravel::test(app = create)]
async fn the_readme_example_works(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = create!(User {
        name: Some("Ann".to_owned()),
        email: Some("ann@example.test".to_owned())
    })
    .await?;
    let bob = create!(User {
        name: Some("Bob".to_owned()),
        email: Some("bob@example.test".to_owned())
    })
    .await?;

    notifications()
        .await?
        .send(
            SendNotification::new("tasks.assigned", ModelRef::of(&ann))
                .by(ModelRef::of(&bob))
                .with("task", "T-1"),
        )
        .await?;

    let inbox = ann.inbox();
    assert_eq!(inbox.unread_count().await?, 1);
    let item = inbox.first().await?.expect("the notification");
    assert_eq!(item.title, "Task T-1 assigned");
    inbox.mark_read(item.id).await?;
    assert_eq!(inbox.unread_count().await?, 0);
    Ok(())
}
