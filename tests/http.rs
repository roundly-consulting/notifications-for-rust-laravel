//! The JSON API: the inbox, counts, read/unread/archive/delete, acknowledge, preferences and types.

mod common;

use laravel::testing::prelude::*;
use notifications_for_rust_laravel::{ReceivesNotifications, SendNotification, notifications};
use serde_json::{Value, json};

use common::{at, r};

async fn seed(app: &Application) -> laravel::Result<(common::User, common::User)> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let api = notifications().await?;
    api.send(
        SendNotification::new("golden.task_assigned", r(&ann))
            .by(r(&bob))
            .in_context("board-3")
            .with("task", "1"),
    )
    .await?;
    api.send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "2"))
        .await?;
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    Ok((ann, bob))
}

#[laravel::test(app = common::create)]
async fn the_inbox_lists_pages_and_filters(app: Application) -> laravel::Result<()> {
    let (ann, _) = seed(&app).await?;
    let response = app.get("/notifications/inbox?per_page=2").acting_as(&ann).await;
    response
        .assert_ok()
        .assert_json_count_at("data", 2)
        .assert_json_path("meta.total", 3)
        .assert_json_path("meta.per_page", 2)
        .assert_json_path("meta.last_page", 2);
    let body = response.json();
    assert!(
        body["links"]["next"]
            .as_str()
            .is_some_and(|next| next.contains("page=2"))
    );
    assert!(!body.to_string().contains("\\\\"), "no class names: {body}");

    app.get("/notifications/inbox?filter[context]=board-3")
        .acting_as(&ann)
        .await
        .assert_json_count_at("data", 1);
    app.get("/notifications/inbox?filter%5Bcategory%5D=security")
        .acting_as(&ann)
        .await
        .assert_json_count_at("data", 1)
        .assert_json_path("data.0.type", "security.login");
    app.get("/notifications/inbox?filter[type]=golden.task_assigned")
        .acting_as(&ann)
        .await
        .assert_json_count_at("data", 2);
    app.get("/notifications/inbox?filter[status]=read")
        .acting_as(&ann)
        .await
        .assert_json_count_at("data", 0);
    app.get("/notifications/inbox?filter[status]=all&page=2&per_page=2")
        .acting_as(&ann)
        .await
        .assert_json_count_at("data", 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn bad_inbox_queries_are_refused(app: Application) -> laravel::Result<()> {
    let (ann, _) = seed(&app).await?;
    app.get("/notifications/inbox?filter[status]=nope&per_page=5000")
        .acting_as(&ann)
        .await
        .assert_status(422)
        .assert_json_path_where::<Value>("errors", |errors| {
            errors["filter.status"][0] == "The selected filter.status is invalid." && errors["per_page"].is_array()
        });
    let long = "x".repeat(200);
    app.get(format!("/notifications/inbox?filter[context]={long}"))
        .acting_as(&ann)
        .await
        .assert_status(422);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn items_are_read_unread_archived_and_deleted(app: Application) -> laravel::Result<()> {
    let (ann, bob) = seed(&app).await?;
    let id = ann.inbox().first().await?.expect("an item").id;
    app.post(format!("/notifications/inbox/{id}/read"))
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path_where::<Option<String>>("data.read_at", |read| read.is_some());
    app.delete(format!("/notifications/inbox/{id}/read"))
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path("data.read_at", Value::Null);
    app.post(format!("/notifications/inbox/{id}/archive"))
        .acting_as(&ann)
        .await
        .assert_ok();
    app.delete(format!("/notifications/inbox/{id}/archive"))
        .acting_as(&ann)
        .await
        .assert_ok();
    app.get("/notifications/inbox/counts")
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path("data.unread", 3);

    // Another user's item is not found; so is a malformed id.
    app.post(format!("/notifications/inbox/{id}/read"))
        .acting_as(&bob)
        .await
        .assert_not_found()
        .assert_json_path("code", "inbox_item_not_found");
    app.post("/notifications/inbox/05x/read")
        .acting_as(&ann)
        .await
        .assert_not_found();

    app.post("/notifications/inbox/read-all")
        .acting_as(&ann)
        .json(json!({"context": "board-3"}))
        .await
        .assert_ok()
        .assert_json_path("marked", 1);
    app.post("/notifications/inbox/read-all")
        .acting_as(&ann)
        .json(json!({}))
        .await
        .assert_json_path("marked", 2);
    app.post("/notifications/inbox/read-all")
        .acting_as(&ann)
        .json(json!({"context": 5}))
        .await
        .assert_status(422);

    app.delete(format!("/notifications/inbox/{id}"))
        .acting_as(&ann)
        .await
        .assert_status(204);
    assert!(ann.inbox().find(id).await.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn preferences_show_and_update(app: Application) -> laravel::Result<()> {
    let (ann, _) = seed(&app).await?;
    app.get("/notifications/preferences")
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path("data.digest.frequency.value", "off");
    app.patch("/notifications/preferences")
        .acting_as(&ann)
        .json(json!({
            "channels": {"golden.task_assigned": {"mail": true}},
            "categories": {"news": {"mail": false}},
            "digest": {"frequency": "weekly", "time": "09:15"},
            "quiet_hours": {"start": "22:00", "end": "06:30"},
            "timezone": "Europe/Bratislava",
        }))
        .await
        .assert_ok()
        .assert_json_path("data.digest.frequency.value", "weekly")
        .assert_json_path("data.quiet_hours.start", "22:00")
        .assert_json_path("data.timezone", "Europe/Bratislava");
    app.patch("/notifications/preferences")
        .acting_as(&ann)
        .json(json!({"quiet_hours": null, "timezone": null}))
        .await
        .assert_ok()
        .assert_json_path("data.quiet_hours", Value::Null);
    let refused = app
        .patch("/notifications/preferences")
        .acting_as(&ann)
        .json(json!({
            "channels": {"security.login": {"mail": false}, "nope": {"mail": false}},
            "digest": {"frequency": "hourly", "time": "25:00"},
            "quiet_hours": {"start": "x"},
            "timezone": "Mars/Base",
        }))
        .await;
    refused.assert_status(422);
    let errors = refused.json()["errors"].as_object().cloned().unwrap_or_default();
    for field in [
        "digest.frequency",
        "digest.time",
        "quiet_hours.start",
        "quiet_hours.end",
        "timezone",
    ] {
        assert!(errors.contains_key(field), "{field} in {errors:?}");
    }
    let refused = app
        .patch("/notifications/preferences")
        .acting_as(&ann)
        .json(json!({"channels": {"security.login": {"mail": false}, "nope": {"mail": false}}}))
        .await;
    refused.assert_status(422);
    let errors = refused.json()["errors"].as_object().cloned().unwrap_or_default();
    assert!(errors.keys().any(|key| key.starts_with("channels.")), "{errors:?}");
    app.patch("/notifications/preferences")
        .acting_as(&ann)
        .body("not json")
        .await
        .assert_status(422);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_types_are_listed_without_class_names(app: Application) -> laravel::Result<()> {
    let (ann, _) = seed(&app).await?;
    let response = app.get("/notifications/types").acting_as(&ann).await;
    response.assert_ok();
    let body = response.json();
    let keys: Vec<&str> = body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kind| kind["key"].as_str())
        .collect();
    assert!(keys.contains(&"golden.task_assigned") && keys.contains(&"tasks.due"));
    assert!(!body.to_string().contains("\\\\"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_item_without_a_reminder_acknowledges_nothing(app: Application) -> laravel::Result<()> {
    let (ann, _) = seed(&app).await?;
    let id = ann.inbox().first().await?.expect("an item").id;
    app.post(format!("/notifications/inbox/{id}/acknowledge"))
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path("acknowledged", 0);
    Ok(())
}
