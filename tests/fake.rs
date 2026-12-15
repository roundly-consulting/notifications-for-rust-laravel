//! The fake: it records every write the helper, the handles and the model traits make, and its
//! assertions read them back.

mod common;

use std::sync::Arc;

use laravel::testing::prelude::*;
use notifications_for_rust_laravel::enums::{DigestFrequency, NotificationOperation, ReminderStatus};
use notifications_for_rust_laravel::models::NotificationReminder;
use notifications_for_rust_laravel::preferences::PreferencesUpdate;
use notifications_for_rust_laravel::{
    Channel, NotificationSubject, NotificationsApi, NotificationsError, NotificationsFake, ReceivesNotifications,
    Recipients, Reminder, SendNotification, about, notifications, preferences,
};
use serde_json::Map;

use common::{at, r};

fn faked(app: &Application) -> Arc<NotificationsFake> {
    let fake = NotificationsFake::new();
    app.swap_as(fake.clone() as Arc<dyn NotificationsApi>);
    fake
}

#[laravel::test(app = common::create)]
async fn sends_are_recorded_and_validated(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    fake.assert_nothing_sent();
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), None).await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", Recipients::owner(None)).about(r(&task)))
        .await?;
    assert!(result.outcomes.is_empty() || !result.recipients().is_empty());
    fake.assert_sent("tasks.due", Some(&r(&ann)), Some(&r(&task)), Some(1));
    fake.assert_sent("tasks.due", None, None, None);
    fake.assert_not_sent("golden.task_assigned", None, None);
    assert!(ann.inbox().get(None).await?.is_empty(), "the fake runs nothing");
    // A send the real API would refuse fails here too.
    let error = notifications()
        .await?
        .send(SendNotification::new("nope", r(&ann)))
        .await;
    assert!(matches!(error, Err(NotificationsError::UnknownType { .. })));
    Ok(())
}

#[test]
#[should_panic(expected = "Expected")]
fn a_missing_send_fails_the_assertion() {
    NotificationsFake::new().assert_sent("tasks.due", None, None, None);
}

#[laravel::test(app = common::create)]
async fn inbox_writes_are_recorded(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    let ann = common::user("Ann").await?;
    let inbox = ann.inbox();
    fake.assert_nothing_marked_read();
    fake.assert_nothing_archived();
    inbox.mark_read(common::item(1)).await?;
    inbox.mark_unread(common::item(1)).await?;
    inbox.archive(common::item(2)).await?;
    inbox.unarchive(common::item(2)).await?;
    inbox.delete(common::item(3)).await?;
    inbox.mark_all_read().await?;
    fake.assert_marked_read(Some(&r(&ann)));
    fake.assert_marked_unread(Some(&r(&ann)));
    fake.assert_archived(Some(&r(&ann)));
    fake.assert_unarchived(None);
    fake.assert_deleted(Some(&r(&ann)));
    fake.assert_recorded(NotificationOperation::MarkAllRead, |_| true, Some(1));
    fake.assert_not_recorded(NotificationOperation::Revoke, |_| true);
    let task = common::task("T", None, None).await?;
    about(r(&task)).revoke(None).await?;
    fake.assert_revoked(&r(&task), None);
    notifications()
        .await?
        .inbox_message(
            &r(&ann),
            notifications_for_rust_laravel::InboxMessage::new("team.joined"),
        )
        .await?;
    fake.assert_inbox_message(&r(&ann), Some("team.joined"));
    let subject = r(&task);
    task.delete().await?;
    // The default `keep` forgets nothing, like PHP's fake; the reminders are cancelled.
    fake.assert_not_recorded(NotificationOperation::SubjectDeleted, |_| true);
    fake.assert_reminders_cancelled(&subject, None);
    Ok(())
}

#[laravel::test(app = create_deleting)]
async fn a_deleted_subject_is_forgotten_when_the_mode_says_so(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    let task = common::task("T", None, None).await?;
    let subject = r(&task);
    task.delete().await?;
    fake.assert_reminders_cancelled(&subject, None);
    fake.assert_subject_forgotten(&subject);
    Ok(())
}

fn create_deleting() -> Application {
    common::create_with(&[("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", "delete")])
}

#[laravel::test(app = common::create)]
async fn with_reminders_a_deleted_subject_cancels_its_reminders(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let fake = faked(&app);
    fake.with_reminders(true);
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    let pending = || async {
        NotificationReminder::query()
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .count()
            .await
    };
    assert_eq!(pending().await?, 1);
    task.delete().await?;
    assert_eq!(pending().await?, 0, "the deleted subject's reminders are cancelled");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_fake_records_the_normalised_recipients(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    notifications()
        .await?
        .send(
            SendNotification::new("golden.task_assigned", vec![r(&ann), r(&bob), r(&ann)])
                .with("task", "1")
                .by(r(&bob)),
        )
        .await?;
    fake.assert_not_sent("golden.task_assigned", Some(&r(&bob)), None);
    let sends = fake.recorded(Some(NotificationOperation::Send));
    assert_eq!(sends[0].recipients, vec![r(&ann)]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_fake_resolves_recipients_from_a_trashed_subject(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    let ann = common::user("Ann").await?;
    let mut task = common::task("T", Some(&ann), None).await?;
    let now = laravel::now().timestamp();
    laravel::model::update!(task { deleted_at: Some(now) }).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.due", Recipients::owner(None)).about(r(&task)))
        .await?;
    fake.assert_sent("tasks.due", Some(&r(&ann)), Some(&r(&task)), Some(1));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn preference_writes_are_recorded(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    let ann = common::user("Ann").await?;
    fake.assert_no_preference_changed();
    let prefs = preferences(r(&ann));
    prefs.mute("news.update", None).await?;
    prefs.set("tasks.due", Channel::Mail, true).await?;
    prefs.mute_category("tasks", Some(Channel::Mail)).await?;
    prefs.digest(DigestFrequency::Daily, Some("07:00")).await?;
    prefs.quiet_hours(Some(("22:00", "07:00"))).await?;
    prefs.timezone(Some("Europe/Bratislava")).await?;
    prefs
        .update(&PreferencesUpdate {
            channels: std::collections::BTreeMap::default(),
            categories: std::collections::BTreeMap::default(),
            digest: None,
            quiet_hours: None,
            timezone: Some(None),
        })
        .await?;
    prefs.reset().await?;
    fake.assert_muted(&r(&ann), "news.update");
    fake.assert_preference_set(&r(&ann), "tasks.due", Channel::Mail, true);
    fake.assert_category_preference_set(&r(&ann), "tasks", Channel::Mail, Some(false));
    fake.assert_digest_set(&r(&ann), DigestFrequency::Daily, Some("07:00"));
    fake.assert_quiet_hours_set(&r(&ann), Some(("22:00", "07:00")));
    fake.assert_timezone_set(&r(&ann), Some("Europe/Bratislava"));
    fake.assert_preferences_updated(&r(&ann), |update| update.timezone == Some(None));
    fake.assert_preferences_reset(&r(&ann));
    fake.assert_nothing_unsubscribed();
    assert!(notifications().await?.unsubscribe("bad").await.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn reminder_operations_are_recorded(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let fake = faked(&app);
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    fake.assert_reminders_synced(&r(&task));
    fake.assert_no_reminders_scheduled();
    let subject = about(r(&task));
    subject.schedule("tasks.due", r(&ann), true).await?;
    fake.assert_reminder_scheduled(&r(&task), "tasks.due", Some(true));
    subject
        .remind(
            "tasks.due",
            &Reminder::at(at("2026-04-01 09:00:00")),
            r(&ann),
            &Map::new(),
        )
        .await?;
    subject.snooze("tasks.due", &r(&ann), at("2026-04-02 09:00:00")).await?;
    fake.assert_reminders_snoozed(
        &r(&task),
        Some(&r(&ann)),
        Some("tasks.due"),
        Some(at("2026-04-02 09:00:00")),
    );
    subject.acknowledge(Some("tasks.due"), Some(&r(&ann))).await?;
    fake.assert_acknowledged(&r(&task), Some("tasks.due"));
    subject.cancel(None, None).await?;
    fake.assert_reminders_cancelled(&r(&task), None);
    task.sync_notification_reminders().await?;
    notifications().await?.sweep(None).await?;
    notifications().await?.prune().await?;
    fake.assert_swept();
    fake.assert_pruned();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn with_reminders_the_fake_shows_what_a_reminder_sends(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let fake = faked(&app);
    fake.with_reminders(true);
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    app.travel_to(at("2026-04-09 09:00:00"));
    notifications().await?.fire_due_reminders(None).await?;
    fake.assert_reminded(&r(&ann), "tasks.due", Some(1), Some(&r(&task)));
    fake.assert_not_reminded(&r(&ann), "tasks.overdue", None);
    fake.assert_escalated("tasks.due", None, Some(0), None);
    assert!(!fake.recorded(Some(NotificationOperation::Send)).is_empty());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn passthrough_runs_everything_for_real(app: Application) -> laravel::Result<()> {
    let fake = faked(&app);
    fake.passthrough(true);
    let ann = common::user("Ann").await?;
    notifications()
        .await?
        .send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "1"))
        .await?;
    fake.assert_sent("golden.task_assigned", Some(&r(&ann)), None, Some(1));
    assert_eq!(ann.inbox().get(None).await?.len(), 1);
    let item = ann.inbox().first().await?.expect("an item");
    ann.inbox().mark_read(item.id).await?;
    assert_eq!(ann.unread_notification_count().await?, 0);
    Ok(())
}
