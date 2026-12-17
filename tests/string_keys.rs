//! UUID and ULID keys (the `uuid-keys` / `ulid-keys` features for users, the `*-subject-keys` /
//! `*-context-keys` features, and `uuid-ids` / `ulid-ids` for the package tables): rows store the
//! host keys as the build types them, keys of another type or spelling are refused with the PHP
//! twin's configuration error, and the key-type settings must name the built types.

#![cfg(any(not(user_keys = "bigint"), not(primary_ids = "bigint")))]
// Each test needs one axis; the imports serve whichever runs.
#![allow(unused_imports)]

mod common;

use laravel::testing::prelude::*;
use notifications_for_rust_laravel::models::{InboxItem, NotificationReceipt};
use notifications_for_rust_laravel::{
    ModelRef, NotificationsError, ReceivesNotifications, SendNotification, context_key_type, host_key_type,
    notifications, primary_key_type, subject_key_type,
};

use common::r;

/// The other case of a key: upper case for the lower-case UUID or ULID PHP stores.
fn respelled(key: &str) -> String {
    if key.chars().any(|c| c.is_ascii_lowercase()) {
        key.to_uppercase()
    } else {
        key.to_lowercase()
    }
}

/// A key in mixed case: its first letter upper-cased. Laravel Rust 0.4 parses a mixed-case ULID, so
/// this pins that the package still refuses it.
fn mixed(key: &str) -> String {
    let mut done = false;
    key.chars()
        .map(|c| {
            if !done && c.is_ascii_lowercase() {
                done = true;
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

async fn boot_error(envs: &[(&str, &str)]) -> String {
    common::configure_with(common::provider(), envs)
        .create()
        .boot()
        .await
        .err()
        .map_or_else(String::new, |error| error.to_string())
}

#[cfg(not(user_keys = "bigint"))]
#[laravel::test(app = common::create)]
async fn string_keyed_hosts_are_stored_by_their_keys(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("Write", Some(&ann), None).await?;
    let team = common::team("Ops").await?;
    let result = notifications()
        .await?
        .send(
            SendNotification::new("tasks.due", r(&ann))
                .by(r(&bob))
                .about(r(&task))
                .in_context(r(&team)),
        )
        .await?;
    assert_eq!(result.recipients(), vec![r(&ann)]);
    let item = ann.inbox().first().await?.expect("an item");
    assert_eq!(item.recipient_id, ann.id);
    assert_eq!(item.actor_id, Some(bob.id));
    assert_eq!(item.subject_id, Some(task.id));
    assert_eq!(item.context_id, Some(team.id));
    assert_eq!(item.context_key.as_deref(), Some(format!("Team:{}", team.id).as_str()));
    // The column holds the key as PHP writes it: UUIDs and ULIDs lower case.
    let stored: Option<String> = laravel::db::table("notification_inbox_items")
        .value::<String>(laravel::db::col("recipient_id"))
        .await?;
    assert_eq!(stored, Some(ann.id.to_string()));
    assert_eq!(ann.inbox().counts().await?.unread, 1);
    Ok(())
}

#[cfg(not(user_keys = "bigint"))]
#[laravel::test(app = common::create)]
async fn a_key_of_another_type_or_spelling_is_refused(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    for recipient in [
        ModelRef::new("User", 5),
        ModelRef::new("User", respelled(&ann.id.to_string())),
        ModelRef::new("User", mixed(&ann.id.to_string())),
    ] {
        let error = api
            .send(SendNotification::new("golden.task_assigned", recipient.clone()).with("task", "1"))
            .await
            .expect_err("a recipient keyed unlike key_type");
        let NotificationsError::InvalidConfiguration(message) = error else {
            panic!("{error:?} for {recipient:?}");
        };
        assert!(message.contains("[notifications.key_type]"), "{message}");
        assert!(message.contains(&format!("({})", host_key_type())), "{message}");
    }
    let error = api
        .send(
            SendNotification::new("golden.task_assigned", r(&ann))
                .by(ModelRef::new("User", 7))
                .with("task", "1"),
        )
        .await
        .expect_err("an actor keyed unlike key_type");
    assert!(
        matches!(error, NotificationsError::InvalidConfiguration(_)),
        "{error:?}"
    );
    let error = api
        .send(
            SendNotification::new("golden.task_assigned", r(&ann))
                .in_context(ModelRef::new("Team", "not-a-key"))
                .with("task", "1"),
        )
        .await
        .expect_err("a context keyed unlike context_key_type");
    assert!(
        matches!(&error, NotificationsError::InvalidConfiguration(message) if message.contains("context_key_type")),
        "{error:?}"
    );
    assert_eq!(ann.inbox().get(None).await?.len(), 0, "nothing was written");
    Ok(())
}

#[cfg(not(user_keys = "bigint"))]
#[laravel::test]
async fn the_key_type_settings_must_name_the_built_types() {
    let error = boot_error(&[("NOTIFICATIONS_KEY_TYPE", "bigint")]).await;
    assert!(error.contains("NOTIFICATIONS_KEY_TYPE"), "{error}");
    // No `bigint-keys` feature exists: the hint names the features to turn off.
    assert!(!error.contains("`bigint-keys`"), "{error}");
    assert!(error.contains("`uuid-keys` / `ulid-keys` feature off"), "{error}");
    let error = boot_error(&[("NOTIFICATIONS_KEY_TYPE", "uiid")]).await;
    assert!(error.contains("NOTIFICATIONS_KEY_TYPE"), "{error}");
    // Any case and surrounding blanks name the same type (PHP `KeyType::fromConfig`).
    let spelled = format!("  {}  ", host_key_type().to_uppercase());
    let error = boot_error(&[("NOTIFICATIONS_KEY_TYPE", &spelled)]).await;
    assert_eq!(error, "", "{spelled:?}");
    // A blank subject / context setting follows key_type: fine exactly when the build agrees.
    let error = boot_error(&[("NOTIFICATIONS_SUBJECT_KEY_TYPE", "")]).await;
    assert_eq!(error.is_empty(), subject_key_type() == host_key_type(), "{error}");
    let error = boot_error(&[("NOTIFICATIONS_CONTEXT_KEY_TYPE", " ")]).await;
    assert_eq!(error.is_empty(), context_key_type() == host_key_type(), "{error}");
}

#[cfg(not(primary_ids = "bigint"))]
#[laravel::test(app = common::create)]
async fn package_rows_are_keyed_by_the_built_type(app: Application) -> laravel::Result<()> {
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    let send = || {
        SendNotification::new("golden.task_assigned", r(&ann))
            .with("task", "1")
            .idempotent("order-1")
    };
    api.send(send()).await?;
    api.send(send()).await?;
    assert_eq!(
        NotificationReceipt::query().count().await?,
        1,
        "the receipt row got its key"
    );
    let item = ann.inbox().first().await?.expect("an item");
    let id = item.id.to_string();
    assert_eq!(
        InboxItem::query().find(item.id).await?.map(|found| found.id),
        Some(item.id)
    );
    app.post(format!("/notifications/inbox/{id}/read"))
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path("data.id", id.as_str());
    // Another spelling of the key, or an integer, names no item.
    for other in [respelled(&id), mixed(&id), "1".to_owned()] {
        app.post(format!("/notifications/inbox/{other}/read"))
            .acting_as(&ann)
            .await
            .assert_not_found();
    }
    ann.inbox().mark_unread(item.id).await?;
    assert_eq!(ann.inbox().counts().await?.unread, 1);
    assert_eq!(primary_key_type(), if id.contains('-') { "uuid" } else { "ulid" });
    let error = boot_error(&[("NOTIFICATIONS_PRIMARY_KEY_TYPE", "bigint")]).await;
    assert!(error.contains("NOTIFICATIONS_PRIMARY_KEY_TYPE"), "{error}");
    Ok(())
}

/// Q28: ULID subject keys bind lower case, as PHP's `HasUlids` stores them, so a backfill's keyset
/// walk over subjects PHP wrote moves past every page.
#[cfg(subject_keys = "ulid")]
#[laravel::test(app = common::create)]
async fn a_backfill_over_lower_case_ulids_walks_every_page(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let rows: Vec<_> = (0..201)
        .map(|_| {
            laravel::db::values! {
                id: laravel::str::ulid().to_string().to_ascii_lowercase(),
                title: "Lower",
            }
        })
        .collect();
    laravel::db::table("tasks").insert(rows).await?;
    let walked = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        notifications().await?.backfill_reminders("tasks.due").await
    })
    .await;
    let Ok(walked) = walked else {
        panic!("it repeated a page forever");
    };
    walked?;
    Ok(())
}

/// Q28: ULID package keys bind lower case, as PHP's `HasUlids` stores them, so the prune's chunked
/// deletes remove rows PHP wrote and walk every chunk.
#[cfg(primary_ids = "ulid")]
mod lower_case_ulids {
    use super::*;
    use laravel::db::{self, col, values};
    use notifications_for_rust_laravel::NotificationId;
    use notifications_for_rust_laravel::data::PruneReport;
    use notifications_for_rust_laravel::enums::DeliveryStatus;
    use notifications_for_rust_laravel::models::NotificationDelivery;

    async fn lower(table: &str, id: NotificationId) -> laravel::Result<()> {
        db::table(table)
            .filter(col("id").eq(id))
            .update(values! { id: id.to_string().to_ascii_lowercase() })
            .await?;
        Ok(())
    }

    async fn prunes(app: &Application, table: &str) -> laravel::Result<PruneReport> {
        app.travel((3 * 365 * 24).hours());
        let pruned = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            notifications().await?.prune().await
        })
        .await;
        let Ok(pruned) = pruned else {
            panic!("it repeated a page forever");
        };
        let report = pruned?;
        assert_eq!(db::table(table).count().await?, 0, "{table}: {report:?}");
        Ok(report)
    }

    #[laravel::test(app = common::create)]
    async fn pruning_inbox_items_walks_every_chunk(app: Application) -> laravel::Result<()> {
        for _ in 0..500 {
            let now = laravel::now().timestamp();
            let item =
                laravel::model::create!(InboxItem::factory() { read_at: Some(now), archived_at: Some(now) }).await?;
            lower("notification_inbox_items", item.id).await?;
        }
        assert_eq!(prunes(&app, "notification_inbox_items").await?.inbox_items, 500);
        Ok(())
    }

    #[laravel::test(app = common::create)]
    async fn pruning_deliveries_walks_every_chunk(app: Application) -> laravel::Result<()> {
        for _ in 0..500 {
            let delivery =
                laravel::model::create!(NotificationDelivery::factory() { status: DeliveryStatus::Sent }).await?;
            lower("notification_deliveries", delivery.id).await?;
        }
        assert_eq!(prunes(&app, "notification_deliveries").await?.deliveries, 500);
        Ok(())
    }

    #[laravel::test(app = common::create)]
    async fn pruning_receipts_walks_every_chunk(app: Application) -> laravel::Result<()> {
        for _ in 0..500 {
            let receipt = NotificationReceipt::factory().create().await?;
            lower("notification_receipts", receipt.id).await?;
        }
        assert_eq!(prunes(&app, "notification_receipts").await?.receipts, 500);
        Ok(())
    }
}

/// Q28: ULID user keys are stored lower case, as PHP's `HasUlids` writes them.
#[cfg(user_keys = "ulid")]
#[laravel::test(app = common::create)]
async fn ulid_user_keys_are_stored_lower_case(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.due", r(&ann)))
        .await?;
    let stored: Option<String> = laravel::db::table("notification_inbox_items")
        .value::<String>(laravel::db::col("recipient_id"))
        .await?;
    assert_eq!(stored, Some(ann.id.to_string().to_lowercase()));
    Ok(())
}
