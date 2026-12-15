//! The wire: no class names, swappable actor and subject references, the inbox resource's
//! re-rendering and access re-checks on read.

mod common;

use std::sync::Arc;

use laravel::testing::prelude::*;
use notifications_for_rust_laravel::host::host;
use notifications_for_rust_laravel::{
    Channel, NotificationsError, ReceivesNotifications, SendNotification, TypeBuilder, notifications, resources,
};
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::{ModelRef, RenderReference};
use serde_json::{Value, json};

use common::r;

struct Cards;

#[async_trait]
impl RenderReference for Cards {
    async fn render(&self, role: &str, references: &[ModelRef]) -> laravel::Result<Vec<Value>> {
        Ok(references
            .iter()
            .map(|reference| json!({"id": reference.id, "role": role, "name": "Ada"}))
            .collect())
    }
}

#[laravel::test(app = common::create)]
async fn an_item_carries_basenames_only(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(
            SendNotification::new("tasks.commented", r(&ann))
                .about(r(&task))
                .by(r(&bob)),
        )
        .await?;
    let item = ann.inbox().first().await?.expect("an item");
    let json = resources::inbox_item(&item, Some(&host(ann.clone()))).await?;
    assert_eq!(json["actor"], json!({"id": bob.id, "type": "User"}));
    assert_eq!(json["subject"], json!({"id": task.id, "type": "Task"}));
    assert!(!json.to_string().contains('\\'));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_actor_and_subject_renderers_can_be_swapped(app: Application) -> laravel::Result<()> {
    app.swap_as(Arc::new(Cards) as Arc<dyn RenderReference>);
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(
            SendNotification::new("tasks.commented", r(&ann))
                .about(r(&task))
                .by(r(&bob)),
        )
        .await?;
    let item = ann.inbox().first().await?.expect("an item");
    let json = resources::inbox_item(&item, None).await?;
    assert_eq!(
        json["actor"],
        json!({"id": bob.id, "role": "notifications.actor", "name": "Ada"})
    );
    assert_eq!(json["subject"]["role"], "notifications.subject");
    Ok(())
}

fn guarded() -> TypeBuilder {
    TypeBuilder::new("tasks.unguarded")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .title(|_| "x".to_owned())
}

fn create_rechecking() -> Application {
    common::configure_with(
        common::provider().kind(guarded().make()),
        &[("NOTIFICATIONS_INBOX_RECHECK", "true")],
    )
    .create()
}

#[laravel::test(app = create_rechecking)]
async fn a_type_without_an_access_check_fails_loud(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let error = notifications()
        .await?
        .send(SendNotification::new("tasks.unguarded", r(&ann)).about(r(&task)))
        .await;
    assert!(
        matches!(error, Err(NotificationsError::MissingAccessCheck { .. })),
        "{error:?}"
    );
    Ok(())
}

#[laravel::test(app = create_rechecking)]
async fn recheck_on_read_hides_items_of_a_deleted_subject(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    assert_eq!(ann.inbox().get(None).await?.len(), 1);
    laravel::db::table("tasks").delete().await?;
    assert!(ann.inbox().get(None).await?.is_empty());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trashed_subject_or_actor_renders_as_null(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let mut task = common::task("T", None, None).await?;
    let mut by = common::task("Bot", None, None).await?;
    notifications()
        .await?
        .send(
            SendNotification::new("tasks.commented", r(&ann))
                .about(r(&task))
                .by(r(&by)),
        )
        .await?;
    let now = laravel::now().timestamp();
    laravel::model::update!(task { deleted_at: Some(now) }).await?;
    laravel::model::update!(by { deleted_at: Some(now) }).await?;
    let item = notifications_for_rust_laravel::models::InboxItem::query()
        .first()
        .await?
        .expect("an item");
    let json = resources::inbox_item(&item, Some(&host(ann.clone()))).await?;
    assert_eq!(json["subject"], Value::Null);
    assert_eq!(json["actor"], Value::Null);
    Ok(())
}
