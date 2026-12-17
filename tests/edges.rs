//! Edge cases: every preference problem a batch update names, a replayed fan-out, pruning runs
//! and reminders, the time and key helpers, the type registry and the handles' accessors.

mod common;

use std::collections::BTreeMap;

use laravel::model::update;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::enums::{DigestFrequency, DigestRunStatus, ReminderStatus};
use notifications_for_rust_laravel::host::{Context, identity, int_key};
use notifications_for_rust_laravel::models::{DigestRun, NotificationReceipt, NotificationReminder};
use notifications_for_rust_laravel::preferences::{DigestPreferenceData, PreferencesUpdate, problems};
use notifications_for_rust_laravel::time::{Duration, QuietHours, add, format_utc, is_time, iso8601, sub, zone};
use notifications_for_rust_laravel::types::TypeRegistry;
use notifications_for_rust_laravel::{
    InboxFilter, NotificationsConfig, ReceivesNotifications, SendNotification, about, inbox, notifications,
};
use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey};
use serde_json::Map;

use common::{at, r};

fn map(entries: &[(&str, &str, bool)]) -> BTreeMap<String, BTreeMap<String, bool>> {
    let mut map: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
    for (key, channel, on) in entries {
        map.entry((*key).to_owned())
            .or_default()
            .insert((*channel).to_owned(), *on);
    }
    map
}

#[laravel::test(app = common::create)]
async fn a_batch_update_names_every_problem_by_field(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let update = PreferencesUpdate {
        channels: map(&[
            ("nope", "mail", false),
            ("tasks.due", "sms", false),
            ("security.login", "mail", false),
            ("tasks.due", "inbox", false),
        ]),
        categories: map(&[
            ("nope", "mail", false),
            ("tasks", "sms", false),
            ("tasks", "inbox", false),
        ]),
        digest: Some(DigestPreferenceData {
            frequency: DigestFrequency::Daily,
            time: Some("7".to_owned()),
        }),
        quiet_hours: Some(Some(QuietHours {
            start: "x".to_owned(),
            end: "x".to_owned(),
        })),
        timezone: Some(Some("Mars/Base".to_owned())),
    };
    let found = problems(&update, &TypeRegistry::current().await, &NotificationsConfig::current());
    let fields: Vec<&str> = found.iter().map(|(field, _)| field.as_str()).collect();
    for field in [
        "channels.nope",
        "channels.tasks.due",
        "channels.security.login.mail",
        "channels.tasks.due.inbox",
        "categories.nope",
        "categories.tasks",
        "categories.tasks.inbox",
        "digest.time",
        "quiet_hours.start",
        "quiet_hours.end",
        "quiet_hours",
        "timezone",
    ] {
        assert!(fields.contains(&field), "{field} in {fields:?}");
    }
    Ok(())
}

fn create_fanning_out() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_FAN_OUT_QUEUE_ABOVE", "1"),
        ("NOTIFICATIONS_FAN_OUT_CHUNK", "1"),
    ])
}

#[laravel::test(app = create_fanning_out)]
async fn a_replayed_keyed_fan_out_delivers_once(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let api = notifications().await?;
    let send = || {
        SendNotification::new("golden.task_assigned", vec![r(&ann), r(&bob)])
            .with("task", "1")
            .idempotent("batch-1")
    };
    assert_eq!(api.send(send()).await?.queued, 2);
    // As in PHP, a replay still reports and dispatches its chunks; the receipts stop the delivery.
    api.send(send()).await?;
    assert_eq!(ann.inbox().get(None).await?.len(), 1);
    assert_eq!(NotificationReceipt::query().count().await?, 2);
    // A new recipient on the same key still gets it.
    let carl = common::user("Carl").await?;
    api.send(
        SendNotification::new("golden.task_assigned", vec![r(&ann), r(&carl)])
            .with("task", "1")
            .idempotent("batch-1"),
    )
    .await?;
    assert_eq!(carl.inbox().get(None).await?.len(), 1);
    assert_eq!(ann.inbox().get(None).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = create_fanning_out)]
async fn an_unkeyed_fan_out_gets_an_upper_case_ulid_key(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let queue = laravel::queue::fake();
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", vec![r(&ann), r(&bob)]).with("task", "1"))
        .await?;
    // PHP: `'fanout:'.Str::ulid()`, upper case.
    queue.assert_pushed_where::<notifications_for_rust_laravel::jobs::DeliverToRecipientsJob>(|job| {
        job.idempotency_key
            .as_deref()
            .and_then(|key| key.strip_prefix("fanout:"))
            .is_some_and(|ulid| ulid.len() == 26 && !ulid.bytes().any(|byte| byte.is_ascii_lowercase()))
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn prune_deletes_old_runs_and_reminders_but_keeps_busy_ones(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-01-01 06:00:00"));
    let mut sent = DigestRun::factory().create().await?;
    update!(sent {
        status: DigestRunStatus::Sent
    })
    .await?;
    let mut done = NotificationReminder::factory().create().await?;
    update!(done {
        status: ReminderStatus::Sent
    })
    .await?;
    let mut parent = NotificationReminder::factory().create().await?;
    update!(parent {
        status: ReminderStatus::Sent,
        rule: Some("other".to_owned())
    })
    .await?;
    let mut child = NotificationReminder::factory().create().await?;
    update!(child {
        parent_id: Some(parent.id),
        rule: Some("child".to_owned()),
        level: 1
    })
    .await?;
    app.travel_to(at("2026-09-01 06:00:00"));
    let report = notifications().await?.prune().await?;
    assert_eq!(report.digest_runs, 1);
    assert_eq!(report.reminders, 1, "the parent of a pending escalation stays");
    assert!(NotificationReminder::query().find(parent.id).await?.is_some());
    Ok(())
}

#[test]
fn durations_parse_strictly_and_leniently() {
    assert_eq!(
        Duration::iso("P1Y2M3W4DT5H6M7S")
            .map(|duration| duration.to_iso())
            .as_deref(),
        Some("P1Y2M25DT5H6M7S")
    );
    for bad in ["", "P", "PT", "P1", "PTX", "1D", "P-1D", "P1DT"] {
        assert!(Duration::iso(bad).is_none(), "{bad}");
    }
    for (value, seconds) in [("1 week", 604_800), ("3 hours", 10_800), ("90 sec", 90), ("2 min", 120)] {
        assert_eq!(
            Duration::lenient(value).map(|duration| duration.total_seconds()),
            Some(seconds),
            "{value}"
        );
    }
    assert_eq!(Duration::lenient("1 year").map(|duration| duration.years), Some(1));
    assert!(Duration::lenient("5 fortnights").is_none());
    assert_eq!(Duration::from_seconds(90).to_iso(), "PT90S");
    assert_eq!(Duration::from_seconds(0).to_iso(), "PT0S");
    let start = at("2026-01-31 10:00:00");
    let month = Duration::iso("P1M").expect("a month");
    assert_eq!(format_utc(add(start, &month)), "2026-02-28 10:00:00");
    assert_eq!(
        format_utc(sub(start, &Duration::from_seconds(60))),
        "2026-01-31 09:59:00"
    );
    assert_eq!(iso8601(start), "2026-01-31T10:00:00+00:00");
    assert!(is_time("00:00") && is_time("23:59") && !is_time("24:00") && !is_time("7:00"));
    assert!(zone("Nowhere/City").is_none());
    let _ = month.as_span();
    assert_eq!(month.plus_times(2, &month).months, 3);
}

#[test]
fn keys_and_contexts_normalise() {
    assert_eq!(int_key(&RefKey::from("5")), Some(5));
    assert_eq!(int_key(&RefKey::from("05")), None);
    assert_eq!(int_key(&RefKey::from("x")), None);
    assert_eq!(int_key(&RefKey::from(7_i64)), Some(7));
    assert_eq!(identity(&ModelRef::new("User", 5)), "User:5");
    let context = Context::of(ModelRef::new("Team", 1)).labelled("Ops");
    assert!(matches!(context, Context::Model { .. }));
}

#[laravel::test(app = common::create)]
async fn the_registry_answers_by_key_category_and_subject(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let types = TypeRegistry::current().await;
    assert!(types.keys().contains(&"tasks.due".to_owned()));
    assert!(types.has("tasks.due") && !types.has("nope"));
    assert!(types.find("nope").is_err());
    assert!(types.has_category("tasks"));
    assert!(types.categories().iter().any(|category| category.key == "security"));
    assert!(types.for_subject("Task").iter().any(|kind| kind.key() == "tasks.due"));
    assert_eq!(types.in_category("news").len(), 1);
    assert!(types.by_key().contains_key("team.joined"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_handles_expose_their_state(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), Some(at("2026-04-10 06:00:00"))).await?;
    let handle = inbox(r(&ann))
        .unread()
        .category("tasks")
        .kind("tasks.due")
        .since(at("2026-03-01 00:00:00"));
    assert_eq!(handle.recipient(), &r(&ann));
    assert!(matches!(handle.filter(), InboxFilter { .. }));
    let subject = about(r(&task));
    assert_eq!(subject.subject(), &r(&task));
    let send = subject.notification("tasks.due", r(&ann));
    assert_eq!(send.kind, "tasks.due");
    subject.send("tasks.due", r(&ann), Map::new()).await?;
    assert_eq!(handle.get(None).await?.len(), 1);
    assert_eq!(handle.read().get(None).await?.len(), 0);
    assert_eq!(subject.sync(None).await?, 0);
    assert_eq!(subject.pending(None).await?.len(), 1);
    app.travel(1.day());
    let url = notifications_for_rust_laravel::unsubscribe_url(&r(&ann), "tasks.due").await;
    assert!(url.is_none(), "links are off by default");
    Ok(())
}
