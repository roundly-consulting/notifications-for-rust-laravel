//! Reminders: scheduling from the subject's anchor, moving, cancelling, firing, escalation,
//! repeating chains, snoozing, acknowledging, ad-hoc reminders and backfill.

mod common;

use laravel::model::update;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::enums::{CancelReason, ReminderKind, ReminderStatus};
use notifications_for_rust_laravel::host::Host;
use notifications_for_rust_laravel::models::NotificationReminder;
use notifications_for_rust_laravel::recipients::RecipientResolver;
use notifications_for_rust_laravel::{
    Channel, NotificationSubject, NotificationsError, ReceivesNotifications, Recipients, Reminder, SendNotification,
    TypeBuilder, about, async_trait, notifications,
};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use common::{Task, User, at, r};

struct Managers;

#[async_trait]
impl RecipientResolver for Managers {
    async fn resolve(&self, _subject: Option<&Host>, _args: &Map<String, Value>) -> laravel::Result<Vec<ModelRef>> {
        Ok(User::query()
            .filter(User::role.eq("manager".to_owned()))
            .get()
            .await?
            .iter()
            .map(r)
            .collect())
    }
}

fn overdue() -> TypeBuilder {
    TypeBuilder::new("tasks.overdue")
        .category("tasks")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|payload| format!("Overdue: {}", payload.data_str("offset").unwrap_or_default()))
        .reminders([Reminder::after("due_at", ["PT1H"])
            .to(Recipients::owner(None))
            .escalate("P1D", Recipients::using("managers", Map::new()), None)])
}

fn nag() -> TypeBuilder {
    TypeBuilder::new("tasks.nag")
        .category("tasks")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|_| "Still open".to_owned())
        .reminders([Reminder::every("P1D")
            .from("due_at")
            .times(3)
            .key("nag")
            .acknowledged_on_read(true)])
}

fn ping() -> TypeBuilder {
    TypeBuilder::new("tasks.ping")
        .category("tasks")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|payload| format!("Ping {}", payload.data_str("note").unwrap_or_default()))
}

fn create() -> Application {
    common::configure_with(
        common::provider()
            .kind(overdue().make())
            .kind(nag().make())
            .kind(ping().make())
            .resolver("managers", Managers),
        &[],
    )
    .create()
}

async fn pending(task: &Task, kind: &str) -> laravel::Result<Vec<NotificationReminder>> {
    Ok(about(r(task)).pending(Some(kind)).await?)
}

#[laravel::test(app = create)]
async fn a_new_subject_schedules_its_reminders_and_a_moved_date_moves_them(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let mut task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let rows = pending(&task, "tasks.due").await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].due_at, at("2026-04-09 09:00:00"));
    assert_eq!(rows[0].kind, ReminderKind::Reminder);

    update!(task {
        due_at: Some(at("2026-04-12 09:00:00"))
    })
    .await?;
    let rows = pending(&task, "tasks.due").await?;
    assert_eq!(rows[0].due_at, at("2026-04-11 09:00:00"));

    // Another attribute changing re-syncs nothing.
    update!(task {
        title: "Rewrite".to_owned()
    })
    .await?;
    assert_eq!(pending(&task, "tasks.due").await?[0].due_at, at("2026-04-11 09:00:00"));

    update!(task { due_at: None }).await?;
    assert!(pending(&task, "tasks.due").await?.is_empty());
    let all = about(r(&task)).reminders(Some("tasks.due")).await?;
    assert_eq!(all[0].cancel_reason, Some(CancelReason::AnchorCleared));
    Ok(())
}

#[laravel::test(app = create)]
async fn a_deleted_subject_cancels_its_reminders(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let subject = r(&task);
    task.delete().await?;
    let all = about(subject).reminders(Some("tasks.due")).await?;
    assert_eq!(all[0].status, ReminderStatus::Cancelled);
    assert_eq!(all[0].cancel_reason, Some(CancelReason::SubjectDeleted));
    Ok(())
}

#[laravel::test(app = create)]
async fn a_past_offset_is_never_back_filled(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-04-10 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    assert!(pending(&task, "tasks.due").await?.is_empty());
    Ok(())
}

#[laravel::test(app = create)]
async fn a_due_reminder_fires_to_the_owner_and_escalates_unless_acknowledged(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let boss = common::user_in("Boss", common::team("Ops").await?.id, "manager").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let api = notifications().await?;

    app.travel_to(at("2026-04-09 09:00:00"));
    let (fired, _) = api.fire_due_reminders(Some(ReminderKind::Reminder)).await?;
    assert_eq!(fired, 1);
    let item = ann.inbox().kind("tasks.due").first().await?.expect("the reminder");
    assert!(item.reminder_id.is_some());
    assert_eq!(
        about(r(&task)).reminders(Some("tasks.due")).await?[0].status,
        ReminderStatus::Sent
    );

    // The overdue reminder fires an hour after, then escalates a day later.
    app.travel_to(at("2026-04-10 10:00:00"));
    api.fire_due_reminders(None).await?;
    assert_eq!(ann.inbox().kind("tasks.overdue").get(None).await?.len(), 1);
    app.travel_to(at("2026-04-11 10:00:00"));
    let (_, escalated) = api.fire_due_reminders(None).await?;
    assert_eq!(escalated, 1);
    assert_eq!(boss.inbox().kind("tasks.overdue").get(None).await?.len(), 1);

    // A second run fires nothing again.
    assert_eq!(api.fire_due_reminders(None).await?, (0, 0));
    Ok(())
}

#[laravel::test(app = create)]
async fn an_acknowledged_reminder_does_not_escalate(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let boss = common::user_in("Boss", common::team("Ops").await?.id, "manager").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let api = notifications().await?;
    app.travel_to(at("2026-04-10 10:00:00"));
    api.fire_due_reminders(None).await?;
    let item = ann.inbox().kind("tasks.overdue").first().await?.expect("the reminder");
    app.post(format!("/notifications/inbox/{}/acknowledge", item.id))
        .acting_as(&ann)
        .await
        .assert_ok()
        .assert_json_path_where::<i64>("acknowledged", |count| count >= 1);
    app.travel_to(at("2026-04-11 10:00:00"));
    api.fire_due_reminders(None).await?;
    assert!(boss.inbox().get(None).await?.is_empty());
    let _ = task;
    Ok(())
}

#[laravel::test(app = create)]
async fn a_repeating_chain_reminds_until_times_and_read_acknowledges_it(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-03-29 06:00:00"))).await?;
    let started = about(r(&task))
        .schedule("tasks.nag", vec![r(&ann), r(&bob)], false)
        .await?;
    assert_eq!(started.len(), 2);
    let api = notifications().await?;
    for day in ["2026-03-30 06:00:00", "2026-03-31 06:00:00"] {
        app.travel_to(at(day));
        api.fire_due_reminders(None).await?;
    }
    let reminders = bob.inbox().kind("tasks.nag").get(None).await?;
    assert_eq!(reminders.len(), 2, "one item per firing");
    // Reading acknowledges Ann's chain only.
    let item = ann.inbox().kind("tasks.nag").first().await?.expect("a nag");
    ann.inbox().mark_read(item.id).await?;
    for day in ["2026-04-01 06:00:00", "2026-04-02 06:00:00", "2026-04-03 06:00:00"] {
        app.travel_to(at(day));
        api.fire_due_reminders(None).await?;
    }
    assert_eq!(ann.inbox().kind("tasks.nag").get(None).await?.len(), 2);
    assert_eq!(bob.inbox().kind("tasks.nag").get(None).await?.len(), 3, "times(3)");
    Ok(())
}

#[laravel::test(app = create)]
async fn a_chain_snoozes_and_cancels(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-03-29 06:00:00"))).await?;
    about(r(&task)).schedule("tasks.nag", r(&ann), false).await?;
    let snoozed = about(r(&task))
        .snooze("tasks.nag", &r(&ann), at("2026-04-05 06:00:00"))
        .await?;
    assert_eq!(snoozed, 1);
    let rows = pending(&task, "tasks.nag").await?;
    assert!(rows[0].due_at >= at("2026-04-05 06:00:00"));
    let error = about(r(&task))
        .snooze("tasks.due", &r(&ann), at("2026-04-05 06:00:00"))
        .await;
    assert!(
        matches!(error, Err(NotificationsError::InvalidSnooze { .. })),
        "{error:?}"
    );
    assert_eq!(about(r(&task)).cancel(Some("tasks.nag"), None).await?, 1);
    assert!(pending(&task, "tasks.nag").await?.is_empty());
    // Sync does not restart a cancelled chain.
    task.sync_notification_reminders().await?;
    assert!(pending(&task, "tasks.nag").await?.is_empty());
    Ok(())
}

#[laravel::test(app = create)]
async fn an_ad_hoc_reminder_fires_at_its_instant_and_replaces_on_its_key(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), None).await?;
    let mut data = Map::new();
    data.insert("note".into(), json!("hello"));
    let rule = Reminder::at(at("2026-03-29 08:00:00")).key("hello");
    let rows = about(r(&task)).remind("tasks.ping", &rule, r(&ann), &data).await?;
    assert_eq!(rows.len(), 1);
    let rule = Reminder::at(at("2026-03-29 09:00:00")).key("hello");
    about(r(&task)).remind("tasks.ping", &rule, r(&ann), &data).await?;
    let rows = pending(&task, "tasks.ping").await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].due_at, at("2026-03-29 09:00:00"));
    app.travel_to(at("2026-03-29 09:00:00"));
    notifications().await?.fire_due_reminders(None).await?;
    let item = ann.inbox().kind("tasks.ping").first().await?.expect("the ping");
    assert_eq!(item.title, "Ping hello");

    // Repeating and closure rules can't be ad hoc.
    let error = about(r(&task))
        .remind("tasks.ping", &Reminder::every("P1D"), r(&ann), &data)
        .await;
    assert!(error.is_err());
    Ok(())
}

#[laravel::test(app = create)]
async fn a_reminder_too_late_after_downtime_is_skipped(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    app.travel_to(at("2026-04-09 09:00:00"));
    app.travel(3.days());
    notifications()
        .await?
        .fire_due_reminders(Some(ReminderKind::Reminder))
        .await?;
    let rows = about(r(&task)).reminders(Some("tasks.due")).await?;
    assert_ne!(rows[0].status, ReminderStatus::Sent);
    assert!(ann.inbox().kind("tasks.due").get(None).await?.is_empty());
    Ok(())
}

#[laravel::test(app = create)]
async fn a_send_level_escalation_chains_and_stops_on_acknowledge(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let boss = common::user("Boss").await?;
    let task = common::task("Write", Some(&ann), None).await?;
    let api = notifications().await?;
    api.send(
        SendNotification::new("tasks.ping", r(&ann))
            .about(r(&task))
            .escalate("PT2H", r(&boss), None),
    )
    .await?;
    app.travel(3.hours());
    api.fire_due_reminders(Some(ReminderKind::Escalation)).await?;
    assert_eq!(boss.inbox().kind("tasks.ping").get(None).await?.len(), 1);

    let second = common::task("Other", Some(&ann), None).await?;
    api.send(
        SendNotification::new("tasks.ping", r(&ann))
            .about(r(&second))
            .escalate("PT2H", r(&boss), None),
    )
    .await?;
    assert_eq!(
        about(r(&second))
            .acknowledge(Some("tasks.ping"), Some(&r(&ann)))
            .await?,
        1
    );
    app.travel(3.hours());
    api.fire_due_reminders(None).await?;
    assert_eq!(boss.inbox().kind("tasks.ping").get(None).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = create)]
async fn backfill_schedules_subjects_that_predate_the_type(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    // Drop what the listener scheduled, as if the type came later.
    NotificationReminder::query().delete().await?;
    let scheduled = notifications().await?.backfill_reminders("tasks.due").await?;
    assert_eq!(scheduled, 1);
    assert_eq!(pending(&task, "tasks.due").await?.len(), 1);
    Ok(())
}

#[laravel::test(app = create)]
async fn backfill_skips_trashed_subjects(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let live = common::task("Live", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let mut trashed = common::task("Gone", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let now = laravel::now().timestamp();
    laravel::model::update!(trashed { deleted_at: Some(now) }).await?;
    NotificationReminder::query().delete().await?;
    assert_eq!(notifications().await?.backfill_reminders("tasks.due").await?, 1);
    assert_eq!(pending(&live, "tasks.due").await?.len(), 1);
    assert!(pending(&trashed, "tasks.due").await?.is_empty());
    Ok(())
}

#[laravel::test(app = create)]
async fn a_reminder_of_a_gone_subject_or_recipient_is_cancelled_at_fire_time(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let mut row = pending(&task, "tasks.due").await?.remove(0);
    update!(row {
        notification_type: "gone.type".to_owned()
    })
    .await?;
    app.travel_to(at("2026-04-09 09:00:00"));
    notifications().await?.fire_due_reminders(None).await?;
    let row = NotificationReminder::query().find(row.id).await?.expect("the row");
    assert_eq!(row.cancel_reason, Some(CancelReason::UnknownType));
    Ok(())
}

fn chase() -> TypeBuilder {
    TypeBuilder::new("tasks.chase")
        .category("tasks")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|_| "Chase".to_owned())
        .reminders([Reminder::every("P1D")
            .from("due_at")
            .key("chase")
            .until(at("2026-04-20 00:00:00"))
            .when(|task| task.attributes()["title"] != "Done")
            .to(Recipients::owner(None))
            .escalate_after(2, Recipients::using("managers", Map::new()), None)])
}

fn create_chasing() -> Application {
    common::configure_with(
        common::provider()
            .kind(chase().make())
            .kind(ping().make())
            .resolver("managers", Managers),
        &[],
    )
    .create()
}

#[laravel::test(app = create_chasing)]
async fn a_repeating_rule_escalates_after_n_reminders_and_stops_on_its_condition(
    app: Application,
) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let boss = common::user_in("Boss", common::team("Ops").await?.id, "manager").await?;
    let mut task = common::task("Write", Some(&ann), Some(at("2026-04-01 06:00:00"))).await?;
    assert_eq!(
        pending(&task, "tasks.chase").await?.len(),
        1,
        "a chain for the rule's own recipients"
    );
    let api = notifications().await?;
    for day in ["2026-04-02 06:00:00", "2026-04-03 06:00:00"] {
        app.travel_to(at(day));
        api.fire_due_reminders(None).await?;
    }
    assert_eq!(ann.inbox().kind("tasks.chase").get(None).await?.len(), 2);
    // Armed at the second reminder, due one interval later (as in PHP).
    app.travel_to(at("2026-04-04 06:00:00"));
    api.fire_due_reminders(Some(ReminderKind::Escalation)).await?;
    assert_eq!(boss.inbox().kind("tasks.chase").get(None).await?.len(), 1);

    // The anchor moves: the open reminder is re-timed.
    update!(task {
        due_at: Some(at("2026-04-10 06:00:00"))
    })
    .await?;
    let open = pending(&task, "tasks.chase").await?;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].due_at, at("2026-04-11 06:00:00"));
    let _ = ReminderStatus::Pending;

    // The condition fails at fire time.
    update!(task {
        title: "Done".to_owned()
    })
    .await?;
    app.travel_to(at("2026-04-11 06:00:00"));
    api.fire_due_reminders(None).await?;
    assert!(pending(&task, "tasks.chase").await?.is_empty());
    Ok(())
}

#[laravel::test(app = create_chasing)]
async fn a_repeating_chain_ends_at_until_and_skips_late_slots(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-17 06:00:00"))).await?;
    let api = notifications().await?;
    app.travel_to(at("2026-04-18 06:00:00"));
    api.fire_due_reminders(None).await?;
    // Downtime: two days late, the slot is skipped and the chain moves on.
    app.travel_to(at("2026-04-21 07:00:00"));
    api.fire_due_reminders(None).await?;
    assert!(pending(&task, "tasks.chase").await?.is_empty(), "past until()");
    assert_eq!(ann.inbox().kind("tasks.chase").get(None).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = create_chasing)]
async fn an_ad_hoc_reminder_relative_to_a_date_string_follows_its_anchor(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let mut task = common::task("Write", Some(&ann), None).await?;
    update!(task {
        starts_on: Some("2026-04-10".to_owned())
    })
    .await?;
    let rule = Reminder::before("starts_on", ["P1D", "PT1H"]).key("kickoff");
    let rows = about(r(&task))
        .remind("tasks.ping", &rule, r(&ann), &Map::new())
        .await?;
    assert_eq!(rows.len(), 2);
    let mut due: Vec<_> = pending(&task, "tasks.ping")
        .await?
        .into_iter()
        .map(|row| row.due_at)
        .collect();
    due.sort();
    assert_eq!(due, vec![at("2026-04-09 00:00:00"), at("2026-04-09 23:00:00")]);
    update!(task {
        starts_on: Some("2026-04-12 10:00:00".to_owned())
    })
    .await?;
    let mut due: Vec<_> = pending(&task, "tasks.ping")
        .await?
        .into_iter()
        .map(|row| row.due_at)
        .collect();
    due.sort();
    assert_eq!(due, vec![at("2026-04-11 10:00:00"), at("2026-04-12 09:00:00")]);

    // Refused: escalations, conditions, read acknowledgement, bad offsets and an empty anchor.
    let refused = [
        Reminder::before("starts_on", ["P1D"]).escalate("P1D", r(&ann), None),
        Reminder::before("starts_on", ["P1D"]).when(|_| true),
        Reminder::before("starts_on", ["P1D"]).acknowledged_on_read(true),
        Reminder::before("starts_on", ["soon"]),
        Reminder::before("due_at", ["P1D"]),
    ];
    for rule in refused {
        assert!(
            about(r(&task))
                .remind("tasks.ping", &rule, r(&ann), &Map::new())
                .await
                .is_err()
        );
    }
    Ok(())
}

#[laravel::test(app = create)]
async fn template_rules_schedule_with_explicit_recipients(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let rows = about(r(&task)).schedule("tasks.due", r(&bob), false).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        pending(&task, "tasks.due").await?.len(),
        1,
        "the open row is replaced, not doubled"
    );
    assert!(about(r(&task)).schedule("tasks.ping", r(&bob), false).await?.is_empty());
    assert!(about(r(&task)).schedule("nope", r(&bob), false).await.is_err());
    assert!(about(r(&ann)).schedule("tasks.due", r(&bob), false).await.is_err());
    Ok(())
}

#[laravel::test(app = create_chasing)]
async fn stale_rows_are_cancelled_at_fire_time_with_their_reason(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), None).await?;
    let subject = r(&task);
    let task_id = task.id;
    let row = |kind: ReminderKind, notification_type: &'static str, rule: Option<&'static str>, level: i64| {
        let subject = subject.clone();
        async move {
            let mut row = NotificationReminder::factory().create().await?;
            update!(row {
                kind: kind,
                notification_type: notification_type.to_owned(),
                rule: rule.map(str::to_owned),
                subject_type: subject.kind.clone(),
                subject_id: task_id,
                level: level,
            })
            .await?;
            Ok::<notifications_for_rust_laravel::NotificationId, laravel::Error>(row.id)
        }
    };
    let unknown_type = row(ReminderKind::Reminder, "gone.type", Some("x"), 0).await?;
    let unknown_rule = row(ReminderKind::Reminder, "tasks.chase", Some("nope"), 0).await?;
    let escalation_type = row(ReminderKind::Escalation, "gone.type", None, 1).await?;
    let no_levels = row(ReminderKind::Escalation, "tasks.ping", None, 1).await?;
    app.travel(1.minute());
    let api = notifications().await?;
    api.fire_due_reminders(None).await?;
    api.fire_due_reminders(Some(ReminderKind::Escalation)).await?;
    for (id, reason) in [
        (unknown_type, CancelReason::UnknownType),
        (unknown_rule, CancelReason::UnknownRule),
        (escalation_type, CancelReason::UnknownType),
        (no_levels, CancelReason::UnknownRule),
    ] {
        let row = NotificationReminder::query().find(id).await?.expect("the row");
        assert_eq!(
            (row.status, row.cancel_reason),
            (ReminderStatus::Cancelled, Some(reason)),
            "{id}"
        );
    }
    Ok(())
}

#[laravel::test(app = create)]
async fn backfill_walks_the_subjects_a_page_at_a_time(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    for title in ["A", "B", "C"] {
        common::task(title, Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    }
    NotificationReminder::query().delete().await?;
    let reads = common::record_reads();
    assert_eq!(notifications().await?.backfill_reminders("tasks.due").await?, 3);
    let reads = reads.lock().expect("lock").clone();
    let pages: Vec<&String> = reads.iter().filter(|sql| sql.contains("from tasks ")).collect();
    assert_ne!(pages.len(), 0, "{reads:?}");
    for sql in pages {
        assert!(sql.contains("limit"), "the subjects are read in pages: {sql}");
    }
    Ok(())
}
