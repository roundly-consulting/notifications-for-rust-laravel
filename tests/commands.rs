//! The console commands and maintenance: sweep, prune, types, doctor and reminders:sync.

mod common;

use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::enums::DeliveryStatus;
use notifications_for_rust_laravel::models::{
    InboxItem, NotificationDelivery, NotificationReceipt, NotificationReminder,
};
use notifications_for_rust_laravel::{Channel, ReceivesNotifications, SendNotification, TypeBuilder, notifications};

use common::{at, r};

#[laravel::test(app = common::create)]
async fn sweep_releases_due_work_and_refuses_unknown_parts(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    app.travel(11.minutes());
    app.command("notifications:sweep --only=deliveries")
        .await
        .assert_successful()
        .assert_error_output_contains("Deliveries: 1, digests: 0, reminders: 0, escalations: 0, expired claims: 0.");
    mail.assert_sent_times::<notifications_for_rust_laravel::mail::NotificationMail>(1);
    app.command("notifications:sweep").await.assert_successful();
    app.command("notifications:sweep --only=nope")
        .await
        .assert_exit_code(2)
        .assert_error_output_contains("Unknown part");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn prune_deletes_old_finished_rows(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-01-01 06:00:00"));
    let _mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    api.send(SendNotification::new("security.login", r(&ann)).idempotent("k-1"))
        .await?;
    api.send(SendNotification::new("golden.task_assigned", r(&ann)).with("task", "1"))
        .await?;
    let first = ann.inbox().first().await?.expect("an item");
    ann.inbox().mark_read(first.id).await?;
    ann.inbox().archive(first.id).await?;
    assert_eq!(
        NotificationDelivery::query()
            .filter(NotificationDelivery::status.eq(DeliveryStatus::Sent))
            .count()
            .await?,
        1
    );

    app.travel_to(at("2026-09-01 06:00:00"));
    app.command("notifications:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("inbox items 1, deliveries 1");
    assert_eq!(InboxItem::query().count().await?, 1);
    assert_eq!(NotificationDelivery::query().count().await?, 0);
    assert_eq!(NotificationReceipt::query().count().await?, 0);
    let report = api.prune().await?;
    assert_eq!(report.total(), 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn types_lists_every_registered_type(app: Application) -> laravel::Result<()> {
    app.command("notifications:types")
        .await
        .assert_successful()
        .assert_output_contains("golden.task_assigned")
        .assert_output_contains("tasks.commented")
        .assert_output_contains("PT10M");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn doctor_passes_a_sound_setup(app: Application) -> laravel::Result<()> {
    app.command("notifications:doctor")
        .await
        .assert_successful()
        .assert_error_output_contains("No problems found.")
        .assert_output_contains("notifications:sweep");
    Ok(())
}

fn create_unsound() -> Application {
    let ghost = TypeBuilder::new("ghost.seen")
        .channels([Channel::Inbox])
        .subject_morph("Ghost", false)
        .access(|_, _| true)
        .title(|_| "Boo".to_owned());
    common::configure_with(
        common::provider().kind(ghost.make()),
        &[
            ("NOTIFICATIONS_LIST_UNSUBSCRIBE", "true"),
            ("APP_URL", "http://app.test"),
            ("NOTIFICATIONS_QUEUE_CONNECTION", "sync"),
        ],
    )
    .create()
}

#[laravel::test(app = create_unsound)]
async fn doctor_names_what_is_wrong(app: Application) -> laravel::Result<()> {
    app.command("notifications:doctor")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("[Ghost] is not a registered host model")
        .assert_error_output_contains("List-Unsubscribe-Post")
        .assert_output_contains("sync");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn reminders_sync_backfills_every_type_or_one(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    common::task("Write", Some(&ann), Some(at("2026-04-10 09:00:00"))).await?;
    NotificationReminder::query().delete().await?;
    app.command("notifications:reminders:sync tasks.due")
        .await
        .assert_successful()
        .assert_error_output_contains("tasks.due: 1 subject(s) synced.");
    app.command("notifications:reminders:sync")
        .await
        .assert_successful()
        .assert_error_output_contains("tasks.due:");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn install_prints_the_next_steps(app: Application) {
    app.command("notifications:install")
        .await
        .assert_successful()
        .assert_output_contains("Next steps:")
        .assert_output_contains("laravel migrate")
        .assert_output_contains("schedule.command(\"notifications:sweep\").every_minute();")
        .assert_output_contains("schedule.command(\"notifications:prune\").daily();")
        .assert_output_contains("laravel notifications:doctor");
}
