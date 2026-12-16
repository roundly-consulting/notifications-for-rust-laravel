//! Digests: weekly slots, caps grouped by context, rolling late items over, dropped entries,
//! failures and retries, and recipients that can't be mailed.

mod common;

use std::sync::Arc;

use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::delivery::SuppressionList;
use notifications_for_rust_laravel::enums::{CancelReason, DeliveryStatus, DigestFrequency, DigestRunStatus};
use notifications_for_rust_laravel::mail::NotificationMail;
use notifications_for_rust_laravel::models::{DigestRun, NotificationDelivery};
use notifications_for_rust_laravel::{Channel, SendNotification, TypeBuilder, async_trait, notifications, preferences};

use common::{User, at, r};

fn secret() -> TypeBuilder {
    TypeBuilder::new("news.secret")
        .category("news")
        .channels([Channel::Inbox, Channel::Mail])
        .priority(notifications_for_rust_laravel::Priority::Low)
        .digestible(true)
        .subject_morph("Task", false)
        .access(|_, _| true)
        .sensitive(|_| true)
        .title(|_| "Top secret".to_owned())
}

fn create() -> Application {
    common::configure_with(
        common::provider().kind(secret().make()),
        &[
            ("NOTIFICATIONS_DIGEST_DEFAULT", "daily"),
            ("NOTIFICATIONS_DIGEST_MAX_ITEMS", "3"),
        ],
    )
    .create()
}

async fn send_news(to: &User, n: i64, context: Option<&str>) -> laravel::Result<()> {
    let mut send = SendNotification::new("news.update", r(to)).with("n", n);
    if let Some(context) = context {
        send = send.in_context(context);
    }
    notifications().await?.send(send).await?;
    Ok(())
}

async fn runs() -> laravel::Result<Vec<DigestRun>> {
    DigestRun::query().order_by(DigestRun::id.asc()).get().await
}

#[laravel::test(app = create)]
async fn a_digest_caps_its_lines_groups_them_and_hides_sensitive_items(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    send_news(&ann, 1, Some("board-1")).await?;
    send_news(&ann, 2, Some("board-2")).await?;
    notifications()
        .await?
        .send(SendNotification::new("news.secret", r(&ann)).about(r(&task)))
        .await?;
    send_news(&ann, 4, None).await?;
    send_news(&ann, 5, None).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.sweep(Some(&["digests".to_owned()])).await?;
    mail.assert_sent_times::<NotificationMail>(1);
    mail.assert_sent_where::<NotificationMail>(|sent| {
        let text = sent.text().unwrap_or_default();
        let html = sent.html().unwrap_or_default();
        text.contains("Update 1")
            && !text.contains("Top secret")
            && !text.contains("Update 5")
            && text.contains("2 more")
            && html.contains("<h2>")
    });
    let run = runs().await?.remove(0);
    assert_eq!(run.status, DigestRunStatus::Sent);
    assert_eq!(run.items_count, 5);
    Ok(())
}

#[laravel::test(app = create)]
async fn a_weekly_digest_goes_on_its_day(app: Application) -> laravel::Result<()> {
    // 2026-03-28 is a Saturday.
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    preferences(r(&ann))
        .digest(DigestFrequency::Weekly, Some("09:00"))
        .await?;
    send_news(&ann, 1, None).await?;
    app.travel_to(at("2026-03-29 09:00:00"));
    notifications().await?.send_due_digests().await?;
    mail.assert_nothing_sent();
    app.travel_to(at("2026-03-30 09:00:00"));
    notifications().await?.send_due_digests().await?;
    mail.assert_sent_times::<NotificationMail>(1);
    assert_eq!(runs().await?[0].frequency, DigestFrequency::Weekly);
    Ok(())
}

#[laravel::test(app = create)]
async fn a_late_item_rolls_into_the_next_digest(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    send_news(&ann, 1, None).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.send_due_digests().await?;
    // An item parked for the period that already went out.
    let mut late = NotificationDelivery::factory().for_recipient(&r(&ann)).create().await?;
    update!(late {
        kind: "news.update".to_owned(),
        status: DeliveryStatus::Digest,
        digest_frequency: Some(DigestFrequency::Daily),
        digest_period: Some("2026-03-28".to_owned()),
    })
    .await?;
    notifications().await?.send_due_digests().await?;
    let moved = NotificationDelivery::query().find(late.id).await?.expect("the row");
    assert_eq!(moved.digest_period.as_deref(), Some("2026-03-29"));
    app.travel_to(at("2026-03-29 08:00:00"));
    notifications().await?.send_due_digests().await?;
    mail.assert_sent_times::<NotificationMail>(2);
    Ok(())
}

#[laravel::test(app = create)]
async fn a_digest_whose_entries_all_dropped_sends_nothing(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("news.secret", r(&ann)).about(r(&task)))
        .await?;
    send_news(&ann, 1, None).await?;
    laravel::db::table("tasks").delete().await?;
    preferences(r(&ann)).mute("news.update", Some(Channel::Mail)).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.send_due_digests().await?;
    mail.assert_nothing_sent();
    assert_eq!(runs().await?[0].status, DigestRunStatus::Empty);
    let reasons: Vec<Option<CancelReason>> = NotificationDelivery::query()
        .get()
        .await?
        .into_iter()
        .map(|row| row.cancel_reason)
        .collect();
    assert!(reasons.contains(&Some(CancelReason::SubjectGone)) && reasons.contains(&Some(CancelReason::Muted)));
    Ok(())
}

#[laravel::test(app = create)]
async fn a_gone_or_unmailable_recipient_ends_the_run(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let _mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let nobody = create!(User {
        name: Some("Nobody".to_owned())
    })
    .await?;
    send_news(&ann, 1, None).await?;
    send_news(&nobody, 1, None).await?;
    ann.delete().await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.send_due_digests().await?;
    let statuses: Vec<DigestRunStatus> = runs().await?.into_iter().map(|run| run.status).collect();
    assert!(statuses.contains(&DigestRunStatus::Empty), "{statuses:?}");
    assert!(statuses.contains(&DigestRunStatus::Failed), "{statuses:?}");
    Ok(())
}

struct Everyone;

#[async_trait]
impl SuppressionList for Everyone {
    async fn is_suppressed(&self, _address: &str) -> notifications_for_rust_laravel::error::Result<bool> {
        Ok(true)
    }
}

#[laravel::test(app = create)]
async fn a_suppressed_address_fails_the_run(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    app.swap_as(Arc::new(Everyone) as Arc<dyn SuppressionList>);
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    send_news(&ann, 1, None).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.send_due_digests().await?;
    mail.assert_nothing_sent();
    assert_eq!(runs().await?[0].status, DigestRunStatus::Failed);
    Ok(())
}

fn create_failing() -> Application {
    common::configure_with(
        common::provider(),
        &[
            ("NOTIFICATIONS_DIGEST_DEFAULT", "daily"),
            ("MAIL_MAILER", "resend"),
            ("RESEND_API_KEY", "re_test"),
            ("NOTIFICATIONS_MAIL_MAX_ATTEMPTS", "2"),
        ],
    )
    .create()
}

#[laravel::test(app = create_failing)]
async fn a_failed_digest_retries_then_fails(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let _http = laravel::http::client::fake().with("*", laravel::http::client::response().status(500));
    let ann = common::user("Ann").await?;
    send_news(&ann, 1, None).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    // With the sync queue the sweep's retry pass makes the second attempt at once (as in PHP).
    notifications().await?.send_due_digests().await?;
    let run = runs().await?.remove(0);
    assert_eq!(run.status, DigestRunStatus::Failed);
    assert_eq!(run.attempts, 2);
    Ok(())
}

#[laravel::test(app = create)]
async fn a_crashed_run_is_failed_once_and_a_preview_of_nothing_is_none(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let ann = common::user("Ann").await?;
    assert!(
        notifications_for_rust_laravel::NotificationsManager
            .preview_digest(&r(&ann))
            .await?
            .is_none()
    );
    let mut run = DigestRun::factory().create().await?;
    update!(run {
        status: DigestRunStatus::Sending,
        claimed_at: Some(at("2026-03-28 06:00:00"))
    })
    .await?;
    app.travel(1.hour());
    notifications().await?.sweep(Some(&["claims".to_owned()])).await?;
    assert_eq!(runs().await?[0].status, DigestRunStatus::Failed);
    notifications_for_rust_laravel::NotificationsManager
        .send_digest(run.id)
        .await?;
    assert_eq!(runs().await?[0].status, DigestRunStatus::Failed);
    Ok(())
}

struct ListDown;

#[async_trait]
impl SuppressionList for ListDown {
    async fn is_suppressed(&self, _address: &str) -> notifications_for_rust_laravel::error::Result<bool> {
        Err(laravel::Error::msg("suppression list down").into())
    }
}

#[laravel::test(app = create)]
async fn a_failing_seam_retries_the_run_instead_of_stranding_it(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    app.swap_as(Arc::new(ListDown) as Arc<dyn SuppressionList>);
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    send_news(&ann, 1, None).await?;
    app.travel_to(at("2026-03-28 08:00:00"));
    notifications().await?.send_due_digests().await?;
    let run = runs().await?.remove(0);
    assert_eq!(
        run.status,
        DigestRunStatus::Pending,
        "retried, never stranded `sending`: {run:?}"
    );
    assert_eq!(run.attempts, 2);
    // The next sweep makes the last attempt, then the run fails for good.
    notifications().await?.send_due_digests().await?;
    mail.assert_nothing_sent();
    let run = runs().await?.remove(0);
    assert_eq!((run.status, run.attempts), (DigestRunStatus::Failed, 3), "{run:?}");
    let entry = NotificationDelivery::query().first().await?.expect("the parked entry");
    assert_eq!(entry.cancel_reason, Some(CancelReason::Transport));
    Ok(())
}

#[laravel::test(app = create)]
async fn the_due_sweep_reads_distinct_groups_not_whole_rows(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let _mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    for n in 1..=3 {
        send_news(&ann, n, None).await?;
    }
    app.travel_to(at("2026-03-28 08:00:00"));
    let reads = common::record_reads();
    notifications().await?.send_due_digests().await?;
    let reads = reads.lock().expect("lock").clone();
    let sweep: Vec<&String> = reads
        .iter()
        // Laravel Rust 0.3 names a model's columns instead of `*`, so look for `send_after` in the
        // filter only.
        .filter(|sql| {
            sql.contains("from notification_deliveries")
                && sql
                    .split(" where ")
                    .nth(1)
                    .is_some_and(|filter| filter.contains("send_after"))
        })
        .collect();
    assert_ne!(sweep.len(), 0, "{reads:?}");
    for sql in sweep {
        assert!(sql.contains("distinct"), "the sweep reads the groups only: {sql}");
    }
    assert_eq!(runs().await?[0].status, DigestRunStatus::Sent);
    Ok(())
}
