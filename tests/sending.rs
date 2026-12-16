//! Sending: the inbox, collapsing, idempotency, recipients, access, preferences and validation.

mod common;

use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::enums::{InboxOutcome, MailOutcome};
use notifications_for_rust_laravel::models::{InboxItem, NotificationDelivery};
use notifications_for_rust_laravel::{
    Channel, Context, Inbox, InboxMessage, NotificationsError, ReceivesNotifications, Recipients, SendNotification,
    about, inbox, notifications, preferences,
};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use common::{at, r};

fn error_of<T: std::fmt::Debug>(result: Result<T, NotificationsError>) -> NotificationsError {
    result.expect_err("an error")
}

#[laravel::test(app = common::create)]
async fn a_send_writes_an_inbox_item_and_queues_mail(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let result = notifications()
        .await?
        .send(
            SendNotification::new("tasks.commented", r(&ann))
                .about(r(&common::task("T", None, None).await?))
                .by(r(&bob)),
        )
        .await?;
    assert_eq!(result.kind, "tasks.commented");
    assert_eq!(result.inbox(InboxOutcome::Created).len(), 1);
    assert_eq!(result.recipients(), vec![r(&ann)]);
    assert_eq!(
        result.skipped(),
        [] as [&notifications_for_rust_laravel::RecipientOutcome; 0]
    );
    assert_eq!(ann.unread_notification_count().await?, 1);
    // Trailing: the mail waits for the window.
    assert_eq!(result.mail(MailOutcome::Pending).len(), 1);
    mail.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn events_of_one_subject_collapse_within_the_window(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    for _ in 0..3 {
        api.send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
            .await?;
        app.travel(1.minute());
    }
    let items = ann.inbox().get(None).await?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].count, 3);
    assert_eq!(items[0].title, "New comments (3)");

    // After the window a new item starts.
    app.travel(11.minutes());
    let result = api
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    assert_eq!(result.inbox(InboxOutcome::Created).len(), 1);
    assert_eq!(ann.inbox().get(None).await?.len(), 2);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_read_item_becomes_unread_on_a_new_event_and_archiving_closes_it(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    let send = || SendNotification::new("tasks.commented", r(&ann)).about(r(&task));
    api.send(send()).await?;
    let item = ann.inbox().first().await?.expect("an item");
    ann.inbox().mark_read(item.id).await?;
    assert_eq!(ann.unread_notification_count().await?, 0);
    let result = api.send(send()).await?;
    assert_eq!(result.inbox(InboxOutcome::Collapsed).len(), 1);
    assert_eq!(ann.unread_notification_count().await?, 1);

    ann.inbox().archive(item.id).await?;
    let result = api.send(send()).await?;
    assert_eq!(result.inbox(InboxOutcome::Created).len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_type_without_a_window_never_collapses(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    api.send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "1"))
        .await?;
    api.send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "2"))
        .await?;
    assert_eq!(ann.inbox().get(None).await?.len(), 2);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_idempotency_key_replays_nothing(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    let send = || {
        SendNotification::new("golden.task_assigned", r(&ann))
            .with("task", "1")
            .idempotent("order-1")
    };
    api.send(send()).await?;
    let again = api.send(send()).await?;
    assert_eq!(again.inbox(InboxOutcome::Duplicate).len(), 1);
    assert_eq!(again.skipped().len(), 1);
    assert_eq!(ann.inbox().get(None).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_actor_is_not_notified_of_their_own_action(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let result = notifications()
        .await?
        .send(
            SendNotification::new("golden.task_assigned", vec![r(&ann), r(&bob)])
                .by(r(&ann))
                .with("task", "1"),
        )
        .await?;
    assert_eq!(result.recipients(), vec![r(&bob)]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn merged_resolvers_notify_each_user_once(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let team = common::team("Ops").await?;
    let ann = common::user_in("Ann", team.id, "approver").await?;
    let bob = common::user_in("Bob", team.id, "member").await?;
    let task = common::task("T", Some(&ann), None).await?;
    let to = Recipients::merge([
        Recipients::users([r(&ann)]),
        Recipients::members(r(&team)),
        Recipients::owner(None),
    ]);
    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", to).about(r(&task)))
        .await?;
    // Order-free: integer, UUID and ULID keys sort differently as text.
    let mut reached = result.recipients();
    reached.sort_by_key(|reference| reference.id.to_string());
    let mut expected = vec![r(&ann), r(&bob)];
    expected.sort_by_key(|reference| reference.id.to_string());
    assert_eq!(reached, expected);

    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", Recipients::role(r(&team), "member")).about(r(&task)))
        .await?;
    assert_eq!(result.recipients(), vec![r(&bob)]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_owner_less_subject_and_an_unknown_relation_are_named(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    let result = api
        .send(SendNotification::new("tasks.due", Recipients::owner(None)).about(r(&task)))
        .await?;
    assert_eq!(
        result.outcomes,
        [] as [notifications_for_rust_laravel::RecipientOutcome; 0]
    );
    let error = error_of(
        api.send(SendNotification::new("tasks.due", Recipients::owner(Some("nobody"))).about(r(&task)))
            .await,
    );
    assert!(matches!(error, NotificationsError::NoOwner { .. }), "{error:?}");
    let error = error_of(
        api.send(SendNotification::new("golden.task_assigned", Recipients::owner(None)))
            .await,
    );
    assert!(matches!(error, NotificationsError::NoOwnerSubject), "{error:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_recipient_without_access_gets_nothing(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let blocked = common::user("Blocked").await?;
    let task = common::task("T", None, None).await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", r(&blocked)).about(r(&task)))
        .await?;
    assert_eq!(result.inbox(InboxOutcome::NoAccess).len(), 1);
    assert_eq!(result.mail(MailOutcome::NoAccess).len(), 1);
    assert_eq!(blocked.unread_notification_count().await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_input_is_validated(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    let error = error_of(api.send(SendNotification::new("nope", r(&ann))).await);
    assert!(matches!(error, NotificationsError::UnknownType { .. }), "{error:?}");
    let error = error_of(
        api.send(SendNotification::new("tasks.due", r(&ann)).escalate("P1D", r(&ann), None))
            .await,
    );
    assert!(matches!(error, NotificationsError::SubjectRequired { .. }), "{error:?}");
    let error = error_of(
        api.send(SendNotification::new("golden.task_assigned", r(&ann)).about(r(&task)))
            .await,
    );
    assert!(
        matches!(error, NotificationsError::UnexpectedSubject { .. }),
        "{error:?}"
    );
    let error = error_of(
        api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&ann)))
            .await,
    );
    assert!(matches!(error, NotificationsError::InvalidSubject { .. }), "{error:?}");
    let error = error_of(
        api.send(SendNotification::new("golden.task_assigned", ModelRef::new("Ghost", 1)))
            .await,
    );
    assert!(
        matches!(error, NotificationsError::InvalidRecipient { .. }),
        "{error:?}"
    );
    let huge = "x".repeat(20_000);
    let error = error_of(
        api.send(SendNotification::new("golden.task_assigned", r(&ann)).with("note", huge))
            .await,
    );
    assert!(matches!(error, NotificationsError::DataTooLarge { .. }), "{error:?}");
    let error = error_of(
        api.send(SendNotification::new("golden.task_assigned", r(&ann)).in_context("App\\Models\\Team"))
            .await,
    );
    assert!(matches!(error, NotificationsError::InvalidContext), "{error:?}");
    assert_eq!(InboxItem::query().count().await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_model_context_is_labelled_by_its_name_and_never_by_a_class(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let team = common::team("Ops").await?;
    notifications()
        .await?
        .send(
            SendNotification::new("golden.task_assigned", r(&ann))
                .in_context(r(&team))
                .with("task", "1"),
        )
        .await?;
    let item = ann.inbox().all_contexts().first().await?.expect("an item");
    assert_eq!(item.context_key.as_deref(), Some(format!("Team:{}", team.id).as_str()));
    assert!(!item.context_key.unwrap_or_default().contains('\\'));
    let counts = ann.inbox().counts().await?;
    assert_eq!(counts.unread, 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_same_subject_in_two_contexts_is_two_items(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    for context in ["board-1", "board-2"] {
        api.send(
            SendNotification::new("tasks.commented", r(&ann))
                .about(r(&task))
                .in_context(context),
        )
        .await?;
    }
    assert_eq!(ann.inbox().get(None).await?.len(), 2);
    assert_eq!(ann.inbox().in_context("board-1").get(None).await?.len(), 1);
    assert_eq!(ann.inbox().without_context().get(None).await?.len(), 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_muted_inbox_is_skipped_but_a_mandatory_type_is_not(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    preferences(r(&ann)).mute("news.update", None).await?;
    let result = api
        .send(SendNotification::new("news.update", r(&ann)).with("n", 1))
        .await?;
    assert_eq!(result.mail(MailOutcome::Muted).len(), 1);
    assert!(preferences(r(&ann)).muted("news.update").await?);

    let error = error_of(preferences(r(&ann)).mute("security.login", None).await.map(|_| ()));
    assert!(
        matches!(error, NotificationsError::MandatoryNotification { .. }),
        "{error:?}"
    );
    let result = api.send(SendNotification::new("security.login", r(&ann))).await?;
    assert_eq!(result.inbox(InboxOutcome::Created).len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_inbox_only_type_skips_mail(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("team.joined", r(&ann)))
        .await?;
    assert_eq!(result.mail(MailOutcome::NotInChannels).len(), 1);
    assert_eq!(NotificationDelivery::query().count().await?, 0);
    let item = ann.inbox().in_context("board-3").first().await?.expect("an item");
    assert_eq!(item.context_key.as_deref(), Some("board-3"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_inbox_channel_records_a_message(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let mut data = Map::new();
    data.insert("task".into(), json!("9"));
    let item = notifications()
        .await?
        .inbox_message(
            &r(&ann),
            InboxMessage::new("golden.task_assigned")
                .by(r(&bob))
                .in_context("board-3")
                .with(data),
        )
        .await?
        .expect("an item");
    assert_eq!(item.title, "Task 9 assigned");
    assert_eq!(item.actor(), Some(r(&bob)));
    assert_eq!(NotificationDelivery::query().count().await?, 0);
    // Through the framework's notification channel too.
    laravel::notification::to(&bob).send(Joined).await?;
    assert_eq!(bob.unread_notification_count().await?, 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn revoking_removes_items_and_pending_mail(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", vec![r(&ann), r(&bob)]).about(r(&task)))
        .await?;
    // The item and its pending mail.
    let revoked = about(r(&task)).revoke(Some(&r(&ann))).await?;
    assert_eq!(revoked, 2);
    assert_eq!(ann.unread_notification_count().await?, 0);
    assert_eq!(bob.unread_notification_count().await?, 1);
    assert_eq!(about(r(&task)).revoke(None).await?, 2);
    assert_eq!(bob.unread_notification_count().await?, 0);
    Ok(())
}

fn create_archiving() -> Application {
    common::create_with(&[("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", "archive")])
}

#[laravel::test(app = create_archiving)]
async fn a_deleted_subject_archives_its_items_as_configured(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    task.delete().await?;
    assert_eq!(ann.inbox().get(None).await?.len(), 0);
    assert_eq!(ann.inbox().archived().get(None).await?.len(), 1);
    Ok(())
}

fn create_deleting() -> Application {
    common::create_with(&[("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", "delete")])
}

#[laravel::test(app = create_deleting)]
async fn a_deleted_subject_deletes_its_items_as_configured(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    task.delete().await?;
    assert_eq!(ann.inbox().with_archived().get(None).await?.len(), 0);
    Ok(())
}

fn create_fanning_out() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_FAN_OUT_QUEUE_ABOVE", "2"),
        ("NOTIFICATIONS_FAN_OUT_CHUNK", "2"),
    ])
}

#[laravel::test(app = create_fanning_out)]
async fn a_large_recipient_set_fans_out_in_chunks(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mut users = Vec::new();
    for name in ["A", "B", "C", "D", "E"] {
        users.push(r(&common::user(name).await?));
    }
    let result = notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", users.clone()).with("task", "1"))
        .await?;
    assert_eq!(result.queued, 5);
    assert_eq!(
        result.outcomes,
        [] as [notifications_for_rust_laravel::RecipientOutcome; 0]
    );
    for user in &users {
        assert_eq!(inbox(user.clone()).unread_count().await?, 1);
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_rolled_back_send_leaves_nothing_behind(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let target = r(&ann);
    let outcome: laravel::Result<()> = laravel::db::transaction(async |_| {
        notifications()
            .await?
            .send(SendNotification::new("golden.task_assigned", target.clone()).with("task", "1"))
            .await?;
        Err(laravel::abort(laravel::http::StatusCode::CONFLICT))
    })
    .await;
    assert!(outcome.is_err());
    assert_eq!(InboxItem::query().count().await?, 0);
    assert_eq!(NotificationDelivery::query().count().await?, 0);
    Ok(())
}

struct Joined;

#[laravel::notification]
impl Joined {
    #[via(Inbox)]
    fn inbox(&self, _user: &common::User) -> InboxMessage {
        InboxMessage::new("team.joined")
    }
}

impl laravel::notification::Receives<Inbox> for common::User {
    fn route(&self) -> Option<ModelRef> {
        Some(ModelRef::of(self))
    }
}

#[test]
fn a_context_converts_from_strings_and_references() {
    assert_eq!(Context::from("board-3"), Context::key("board-3"));
    assert_eq!(Context::from("board-3".to_owned()), Context::key("board-3"));
    assert!(matches!(Context::from(ModelRef::new("Team", 1)), Context::Model { .. }));
    let _: Value = json!(Channel::Mail.as_str());
}

#[laravel::test(app = create_deleting)]
async fn a_trashed_subject_forgets_its_items_and_reminders(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let mut task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    assert_eq!(ann.unread_notification_count().await?, 1);
    // Laravel Rust trashes with an update of `deleted_at`.
    let now = laravel::now().timestamp();
    laravel::model::update!(task { deleted_at: Some(now) }).await?;
    assert_eq!(ann.unread_notification_count().await?, 0);
    assert_eq!(ann.inbox().with_archived().get(None).await?.len(), 0);
    Ok(())
}

#[laravel::test(app = create_deleting)]
async fn a_failing_cleanup_rolls_the_hosts_delete_back(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let task_id = task.id;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    laravel::db::manager().before_executing(|query| {
        if query.sql.contains("notification_inbox_items") && !query.read {
            return Err(laravel::Error::msg("inbox is read-only"));
        }
        Ok(())
    });
    let deleted = laravel::db::transaction(async move |_| task.delete().await).await;
    let error = deleted.expect_err("the cleanup fails");
    assert!(!error.is::<laravel::db::AfterCommitError>(), "{error:?}");
    assert!(
        common::Task::query().find(task_id).await?.is_some(),
        "the delete rolled back"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn counts_group_in_the_database_and_never_hydrate_items(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let team = common::team("Ops").await?;
    let api = notifications().await?;
    for (task, context) in [("1", "board-1"), ("2", "board-1"), ("3", "board-2")] {
        api.send(
            SendNotification::new("golden.task_assigned", r(&ann))
                .in_context(context)
                .with("task", task),
        )
        .await?;
    }
    api.send(
        SendNotification::new("golden.task_assigned", r(&ann))
            .in_context(r(&team))
            .with("task", "4"),
    )
    .await?;
    let reads = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = std::sync::Arc::clone(&reads);
    laravel::db::listen(move |query| {
        if query.read {
            seen.lock().expect("lock").push(query.sql.clone());
        }
    });

    let counts = ann.inbox().counts().await?;

    assert_eq!((counts.unread, counts.total), (4, 4));
    let mut contexts: Vec<(String, String, i64)> = counts
        .contexts
        .iter()
        .map(|count| (count.key.clone(), count.label.clone(), count.unread_count))
        .collect();
    contexts.sort();
    assert_eq!(
        contexts,
        vec![
            (format!("Team:{}", team.id), "Ops".to_owned(), 1),
            ("board-1".to_owned(), "board-1".to_owned(), 2),
            ("board-2".to_owned(), "board-2".to_owned(), 1),
        ]
    );
    for sql in reads.lock().expect("lock").iter() {
        let plain = sql.replace(['`', '"'], "");
        // Laravel Rust 0.3 names a model's columns instead of `*`: the title column marks a hydrate.
        assert!(
            !plain.contains("notification_inbox_items.*") && !plain.contains("notification_inbox_items.title"),
            "counts must not hydrate whole items: {sql}"
        );
    }
    Ok(())
}

/// A real SQLite `BUSY` error: a second connection writing to a file another one holds locked.
async fn busy_error() -> laravel::Error {
    use laravel::config::database::ConnectionConfig;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let path = std::env::temp_dir().join(format!("notifications-busy-{}-{nanos}.sqlite", std::process::id()));
    let url = format!("sqlite://{}?mode=rwc&busy_timeout=0", path.display());
    let holder = laravel::db::manager()
        .connect(ConnectionConfig::new(url.clone()))
        .expect("connect");
    holder
        .query("CREATE TABLE t (x INTEGER)")
        .statement()
        .await
        .expect("table");
    let mut held = holder.begin().await.expect("begin");
    held.query("INSERT INTO t VALUES (0)").insert().await.expect("lock");
    let writer = laravel::db::manager()
        .connect(ConnectionConfig::new(url))
        .expect("connect");
    let error = writer
        .query("INSERT INTO t VALUES (1)")
        .insert()
        .await
        .expect_err("the file is locked");
    held.rollback().await.expect("rollback");
    drop((holder, writer));
    let _ = std::fs::remove_file(&path);
    error
}

#[laravel::test(app = common::create)]
async fn a_deadlocked_delivery_is_retried(app: Application) -> laravel::Result<()> {
    let _ = &app;
    if laravel::db::default_connection()?.driver() != laravel::db::Driver::Sqlite {
        return Ok(());
    }
    let ann = common::user("Ann").await?;
    let pending = std::sync::Arc::new(std::sync::Mutex::new(Some(busy_error().await)));
    laravel::db::manager().before_executing(move |query| {
        if !query.read
            && query.sql.contains("notification_inbox_items")
            && let Some(error) = pending.lock().expect("lock").take()
        {
            return Err(error);
        }
        Ok(())
    });

    notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "1"))
        .await?;

    assert_eq!(ann.unread_notification_count().await?, 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unknown_resolver_name_fails_the_send(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let error = error_of(
        notifications()
            .await?
            .send(SendNotification::new(
                "golden.task_assigned",
                Recipients::using("no-such-resolver", Map::new()),
            ))
            .await,
    );
    assert!(
        matches!(&error, NotificationsError::UnknownResolver { resolver } if resolver == "no-such-resolver"),
        "{error:?}"
    );
    assert_eq!((error.code(), error.http_status()), ("unknown_resolver", 500));
    assert!(error.to_string().contains("no-such-resolver"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn recipients_load_in_one_query_per_model_not_one_each(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mut users = Vec::new();
    for name in ["A", "B", "C", "D", "E"] {
        users.push(r(&common::user(name).await?));
    }
    let reads = common::record_reads();
    notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", users).with("task", "1"))
        .await?;
    let reads = reads.lock().expect("lock").clone();
    let loads = reads.iter().filter(|sql| sql.contains("from users")).count();
    assert!(loads <= 2, "{loads} user loads: {reads:#?}");
    Ok(())
}

static CREATED_SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

async fn count_created(
    _event: laravel::event::Event<notifications_for_rust_laravel::events::InboxItemCreated>,
) -> laravel::Result<()> {
    CREATED_SEEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

fn create_listening() -> Application {
    common::configure_with(common::provider(), &[])
        .with_events(|events, _| {
            events.listen(count_created);
        })
        .create()
}

#[laravel::test(app = create_listening)]
async fn events_wait_for_the_commit_and_vanish_on_rollback(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let reference = r(&ann);
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async move |_| {
        notifications()
            .await?
            .send(SendNotification::new("golden.task_assigned", reference).with("task", "1"))
            .await?;
        Err(laravel::Error::msg("roll back"))
    })
    .await;
    assert!(rolled_back.is_err());
    assert_eq!(
        CREATED_SEEN.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a rolled-back item fired its event"
    );
    notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "2"))
        .await?;
    assert_eq!(CREATED_SEEN.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trashed_subject_still_resolves_its_recipients_and_skips_them(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let mut task = common::task("T", Some(&ann), None).await?;
    let now = laravel::now().timestamp();
    laravel::model::update!(task { deleted_at: Some(now) }).await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", Recipients::owner(None)).about(r(&task)))
        .await?;
    assert_eq!(result.inbox(InboxOutcome::NoAccess).len(), 1);
    assert_eq!(result.skipped()[0].recipient, r(&ann));
    Ok(())
}
