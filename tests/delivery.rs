//! Mail: leading and trailing mail, folding, quiet hours, re-checks at delivery, locales, the
//! unsubscribe header, rate limits and failures.

mod common;

use std::sync::Arc;

use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use notifications_for_rust_laravel::delivery::{ResolvesMailAddress, SuppressionList};
use notifications_for_rust_laravel::enums::{CancelReason, DeliveryStatus, MailOutcome};
use notifications_for_rust_laravel::mail::NotificationMail;
use notifications_for_rust_laravel::models::NotificationDelivery;
use notifications_for_rust_laravel::types::NotificationPayload;
use notifications_for_rust_laravel::{
    Channel, NotificationsServiceProvider, Recipients, SendNotification, TypeBuilder, async_trait, host::Host,
    notifications, preferences,
};
use serde_json::json;

use common::{User, at, r};

async fn deliveries() -> laravel::Result<Vec<NotificationDelivery>> {
    NotificationDelivery::query()
        .order_by(NotificationDelivery::id.asc())
        .get()
        .await
}

#[laravel::test(app = common::create)]
async fn a_leading_mail_goes_out_at_once(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("Write", Some(&ann), None).await?;
    notifications()
        .await?
        .send(
            SendNotification::new("tasks.due", Recipients::owner(None))
                .about(r(&task))
                .with("title", "Write"),
        )
        .await?;
    mail.assert_sent_times::<NotificationMail>(1);
    mail.assert_sent_where::<NotificationMail>(|sent| {
        sent.subject() == "Task due: Write"
            && sent.has_to("ann@example.test")
            && sent.html().is_some_and(|html| html.contains("https://app.test/tasks"))
    });
    let rows = deliveries().await?;
    assert_eq!(rows[0].status, DeliveryStatus::Sent);
    assert!(rows[0].sent_at.is_some());

    // A second run sends nothing more.
    assert_eq!(notifications().await?.dispatch_due_deliveries().await?, 0);
    mail.assert_sent_times::<NotificationMail>(1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trailing_mail_goes_once_after_the_window_with_the_final_count(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    for _ in 0..4 {
        let result = api
            .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
            .await?;
        assert!(!result.mail(MailOutcome::Pending).is_empty() || !result.mail(MailOutcome::Folded).is_empty());
        app.travel(1.minute());
    }
    mail.assert_nothing_sent();
    assert_eq!(deliveries().await?.len(), 1);
    app.travel(15.minutes());
    assert_eq!(api.dispatch_due_deliveries().await?, 1);
    mail.assert_sent_times::<NotificationMail>(1);
    mail.assert_sent_where::<NotificationMail>(|sent| {
        sent.subject() == "New comments (4)" && sent.text().is_some_and(|text| text.contains("3 more"))
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn mail_waits_out_quiet_hours_unless_urgent(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 23:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    preferences(r(&ann)).quiet_hours(Some(("22:00", "07:00"))).await?;
    let task = common::task("T", Some(&ann), None).await?;
    let api = notifications().await?;
    api.send(
        SendNotification::new("tasks.due", r(&ann))
            .about(r(&task))
            .with("title", "T"),
    )
    .await?;
    mail.assert_nothing_sent();
    let held = deliveries().await?;
    assert_eq!(held[0].status, DeliveryStatus::Held);
    assert_eq!(held[0].send_after, Some(at("2026-03-29 07:00:00")));

    // Urgent mail passes.
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    mail.assert_sent_times::<NotificationMail>(1);

    app.travel_to(at("2026-03-29 07:00:00"));
    assert_eq!(api.dispatch_due_deliveries().await?, 1);
    mail.assert_sent_times::<NotificationMail>(2);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_delivery_re_checks_mutes_and_the_recipient(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let bob = common::user("Bob").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    api.send(SendNotification::new("tasks.commented", vec![r(&ann), r(&bob)]).about(r(&task)))
        .await?;
    preferences(r(&ann))
        .mute("tasks.commented", Some(Channel::Mail))
        .await?;
    bob.delete().await?;
    app.travel(11.minutes());
    api.dispatch_due_deliveries().await?;
    mail.assert_nothing_sent();
    let rows = deliveries().await?;
    assert_eq!(rows[0].status, DeliveryStatus::Cancelled);
    assert_eq!(rows[0].cancel_reason, Some(CancelReason::Muted));
    assert_eq!(rows[1].cancel_reason, Some(CancelReason::RecipientGone));
    Ok(())
}

/// Q25: a trashed recipient is gone, as PHP's `ModelRefs::find` under `SoftDeletes`.
#[laravel::test(app = common::create)]
async fn a_trashed_recipient_is_gone(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    api.send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    common::trash(&ann).await?;
    app.travel(11.minutes());
    api.dispatch_due_deliveries().await?;
    mail.assert_nothing_sent();
    assert_eq!(deliveries().await?[0].cancel_reason, Some(CancelReason::RecipientGone));
    Ok(())
}

/// Q25: a trashed recipient has nothing to unsubscribe from, as PHP's `UnsubscribeTokens` reads
/// the recipient through `ModelRefs::find` under `SoftDeletes`.
#[laravel::test(app = create_unsubscribing)]
async fn a_trashed_recipient_has_nothing_to_unsubscribe(app: Application) -> laravel::Result<()> {
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    let link = mail
        .sent::<NotificationMail>()
        .iter()
        .find_map(|sent| {
            sent.headers()
                .iter()
                .find(|(key, _)| key == "List-Unsubscribe")
                .map(|(_, value)| value.clone())
        })
        .expect("an unsubscribe header");
    common::trash(&ann).await?;
    let url = link.trim_start_matches('<').trim_end_matches('>');
    let path = url.trim_start_matches("https://app.test");
    app.post(path)
        .await
        .assert_see("There is nothing to unsubscribe from anymore.");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_recipient_without_an_address_is_undeliverable(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let nobody = create!(User {
        name: Some("Nobody".to_owned())
    })
    .await?;
    notifications()
        .await?
        .send(SendNotification::new("security.login", r(&nobody)))
        .await?;
    mail.assert_nothing_sent();
    let rows = deliveries().await?;
    assert_eq!(rows[0].status, DeliveryStatus::Undeliverable);
    assert_eq!(rows[0].cancel_reason, Some(CancelReason::NoAddress));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn each_recipient_gets_mail_in_their_locale(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let jana = create!(User {
        name: Some("Jana".to_owned()),
        email: Some("jana@example.test".to_owned()),
        locale: Some("sk".to_owned()),
    })
    .await?;
    notifications()
        .await?
        .send(SendNotification::new("security.login", vec![r(&ann), r(&jana)]))
        .await?;
    mail.assert_sent_where::<NotificationMail>(|sent| {
        sent.has_to("jana@example.test") && sent.text().is_some_and(|text| text.contains("Dobrý deň, Jana"))
    });
    mail.assert_sent_where::<NotificationMail>(|sent| {
        sent.has_to("ann@example.test") && sent.text().is_some_and(|text| text.contains("Hello Ann"))
    });
    Ok(())
}

fn hostile() -> TypeBuilder {
    TypeBuilder::new("tasks.hostile")
        .category("tasks")
        .channels([Channel::Inbox, Channel::Mail])
        .title(|payload| payload.data_str("title").unwrap_or_default())
        .url(|payload| payload.data_str("url"))
}

fn sensitive() -> TypeBuilder {
    TypeBuilder::new("tasks.secret")
        .category("tasks")
        .channels([Channel::Inbox, Channel::Mail])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .sensitive(|_| true)
        .title(|_| "The secret plan".to_owned())
        .url(|_| Some("https://app.test/secret".to_owned()))
}

fn create_with_more() -> Application {
    common::configure_with(
        common::provider().kind(hostile().make()).kind(sensitive().make()),
        &[("NOTIFICATIONS_PREFERENCES_URL", "https://app.test/settings")],
    )
    .create()
}

#[laravel::test(app = create_with_more)]
async fn user_text_is_escaped_and_unsafe_urls_dropped(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    notifications()
        .await?
        .send(
            SendNotification::new("tasks.hostile", r(&ann))
                .with("title", "<script>x</script>")
                .with("url", "javascript:alert(1)"),
        )
        .await?;
    mail.assert_sent_where::<NotificationMail>(|sent| {
        let html = sent.html().unwrap_or_default();
        html.contains("&lt;script&gt;")
            && !html.contains("<script>")
            && !html.contains("javascript:")
            && html.contains("https://app.test/settings")
    });
    let item = notifications_for_rust_laravel::inbox(r(&ann))
        .first()
        .await?
        .expect("an item");
    assert_eq!(item.url, None);
    Ok(())
}

#[laravel::test(app = create_with_more)]
async fn a_sensitive_subject_gets_a_minimal_mail(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.secret", r(&ann)).about(r(&task)))
        .await?;
    mail.assert_sent_where::<NotificationMail>(|sent| {
        !sent.subject().contains("secret") && !sent.text().unwrap_or_default().contains("The secret plan")
    });
    Ok(())
}

fn create_unsubscribing() -> Application {
    common::create_with(&[("NOTIFICATIONS_LIST_UNSUBSCRIBE", "true")])
}

#[laravel::test(app = create_unsubscribing)]
async fn a_switchable_mail_carries_a_one_click_unsubscribe(app: Application) -> laravel::Result<()> {
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    let sent = mail.sent::<NotificationMail>();
    let header = |subject: &str, name: &str| {
        sent.iter()
            .find(|sent| sent.subject().starts_with(subject))
            .and_then(|sent| {
                sent.headers()
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            })
    };
    let link = header("Task due", "List-Unsubscribe").expect("an unsubscribe header");
    assert_eq!(
        header("Task due", "List-Unsubscribe-Post").as_deref(),
        Some("List-Unsubscribe=One-Click")
    );
    // A mandatory type can't be switched off.
    assert_eq!(header("New sign-in", "List-Unsubscribe"), None);

    let url = link.trim_start_matches('<').trim_end_matches('>');
    let path = url.trim_start_matches("https://app.test");
    app.get(path).await.assert_ok().assert_see("Unsubscribe");
    app.post(path)
        .await
        .assert_ok()
        .assert_see("You will no longer receive emails");
    // The request wrote the option; this test's own in-request option memo predates it.
    let stored: Option<Option<String>> = laravel::db::table("options")
        .filter(laravel::db::col("key").eq("notifications.channels"))
        .value::<Option<String>>(laravel::db::col("value"))
        .await?;
    assert_eq!(
        stored.flatten().as_deref(),
        Some(r#"{"types":{"tasks.due":{"mail":false}},"categories":[]}"#)
    );
    app.post(path).await.assert_ok().assert_see("already");
    // A forged token is refused (403, as PHP); one with foreign characters never reaches the decrypt.
    app.get("/notifications/unsubscribe/not-a-token")
        .await
        .assert_forbidden();
    app.post("/notifications/unsubscribe/not-a-token")
        .await
        .assert_forbidden();
    app.get("/notifications/unsubscribe/bad%20token")
        .await
        .assert_not_found();
    Ok(())
}

struct NoAddress;

#[async_trait]
impl ResolvesMailAddress for NoAddress {
    async fn address(
        &self,
        recipient: &Host,
        _payload: Option<&NotificationPayload>,
    ) -> notifications_for_rust_laravel::error::Result<Option<String>> {
        Ok(recipient
            .name()
            .filter(|name| name == "Ann")
            .map(|_| "routed@example.test".to_owned()))
    }
}

struct Bounced;

#[async_trait]
impl SuppressionList for Bounced {
    async fn is_suppressed(&self, address: &str) -> notifications_for_rust_laravel::error::Result<bool> {
        Ok(address.starts_with("bob"))
    }
}

#[laravel::test(app = common::create)]
async fn an_address_resolver_and_a_suppression_list_apply(app: Application) -> laravel::Result<()> {
    app.swap_as(Arc::new(NoAddress) as Arc<dyn ResolvesMailAddress>);
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let carl = common::user("Carl").await?;
    notifications()
        .await?
        .send(SendNotification::new("security.login", vec![r(&ann), r(&carl)]))
        .await?;
    mail.assert_sent_times::<NotificationMail>(1);
    mail.assert_sent_where::<NotificationMail>(|sent| sent.has_to("routed@example.test"));

    app.swap_as(Arc::new(notifications_for_rust_laravel::delivery::ModelMailAddress) as Arc<dyn ResolvesMailAddress>);
    app.swap_as(Arc::new(Bounced) as Arc<dyn SuppressionList>);
    let bob = common::user("Bob").await?;
    notifications()
        .await?
        .send(SendNotification::new("security.login", r(&bob)))
        .await?;
    let rows = deliveries().await?;
    let last = rows.last().expect("a delivery");
    assert_eq!(last.status, DeliveryStatus::Undeliverable);
    assert_eq!(last.cancel_reason, Some(CancelReason::Suppressed));
    Ok(())
}

fn create_limited() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_MAIL_RATE_LIMIT", "true"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX", "1"),
    ])
}

#[laravel::test(app = create_limited)]
async fn the_rate_limit_defers_mail_past_the_cap(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    mail.assert_sent_times::<NotificationMail>(1);
    let rows = deliveries().await?;
    assert!(
        rows.iter()
            .any(|row| row.status == DeliveryStatus::Pending && row.send_after.is_some())
    );
    // Urgent mail skips the cap.
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    mail.assert_sent_times::<NotificationMail>(2);
    app.travel(61.minutes());
    api.dispatch_due_deliveries().await?;
    mail.assert_sent_times::<NotificationMail>(3);
    Ok(())
}

fn create_failing() -> Application {
    common::create_with(&[
        ("MAIL_MAILER", "resend"),
        ("RESEND_API_KEY", "re_test"),
        ("NOTIFICATIONS_MAIL_MAX_ATTEMPTS", "2"),
    ])
}

#[laravel::test(app = create_failing)]
async fn a_transport_failure_retries_with_backoff_then_fails(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let _http = laravel::http::client::fake().with("*", laravel::http::client::response().status(500).body("down"));
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    let row = deliveries().await?.remove(0);
    assert_eq!(row.status, DeliveryStatus::Pending);
    assert_eq!(row.attempts, 1);
    assert_eq!(row.send_after, Some(at("2026-03-28 10:01:00")));
    app.travel(2.minutes());
    api.dispatch_due_deliveries().await?;
    let row = deliveries().await?.remove(0);
    assert_eq!(row.status, DeliveryStatus::Failed);
    assert_eq!(row.cancel_reason, Some(CancelReason::Transport));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_stale_claim_fails_instead_of_re_sending(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    let mut row = deliveries().await?.remove(0);
    update!(row {
        status: DeliveryStatus::Sending,
        claimed_at: Some(at("2026-03-28 10:00:00"))
    })
    .await?;
    app.travel(11.minutes());
    assert_eq!(
        notifications_for_rust_laravel::NotificationsManager
            .expire_stale_claims()
            .await?,
        1
    );
    let row = deliveries().await?.remove(0);
    assert_eq!(row.status, DeliveryStatus::Failed);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_delivery_of_a_gone_type_is_cancelled(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.commented", r(&ann)).about(r(&task)))
        .await?;
    let mut row = deliveries().await?.remove(0);
    update!(row {
        kind: "gone.type".to_owned()
    })
    .await?;
    app.travel(11.minutes());
    notifications().await?.dispatch_due_deliveries().await?;
    let row = deliveries().await?.remove(0);
    assert_eq!(row.cancel_reason, Some(CancelReason::UnknownType));
    let _ = json!(null);
    let _ = NotificationsServiceProvider::new();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn quiet_hours_hold_mail_until_they_end(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 23:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications_for_rust_laravel::preferences(r(&ann))
        .quiet_hours(Some(("22:00", "07:00")))
        .await?;
    let api = notifications().await?;
    api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    mail.assert_nothing_sent();
    let row = deliveries().await?.remove(0);
    assert_eq!(row.status, DeliveryStatus::Held);
    assert_eq!(row.send_after, Some(at("2026-03-29 07:00:00")));
    // Urgent mail ignores quiet hours.
    api.send(SendNotification::new("security.login", r(&ann))).await?;
    mail.assert_sent_times::<NotificationMail>(1);
    app.travel_to(at("2026-03-29 07:00:01"));
    api.dispatch_due_deliveries().await?;
    mail.assert_sent_times::<NotificationMail>(2);
    Ok(())
}

fn create_skipping() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_MAIL_RATE_LIMIT", "true"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX", "1"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_WHEN_LIMITED", "skip"),
    ])
}

#[laravel::test(app = create_skipping)]
async fn a_skipping_rate_limit_cancels_mail_past_the_cap(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    let api = notifications().await?;
    for _ in 0..2 {
        api.send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
            .await?;
    }
    mail.assert_sent_times::<NotificationMail>(1);
    assert!(
        deliveries()
            .await?
            .iter()
            .any(|row| row.status == DeliveryStatus::Cancelled && row.cancel_reason == Some(CancelReason::RateLimited))
    );
    Ok(())
}

static REPORTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn create_failing_reported() -> Application {
    common::configure_with(
        common::provider(),
        &[
            ("MAIL_MAILER", "resend"),
            ("RESEND_API_KEY", "re_test"),
            ("NOTIFICATIONS_MAIL_MAX_ATTEMPTS", "2"),
        ],
    )
    .with_errors(|errors, _| {
        errors.report_all(|error| REPORTED.lock().expect("lock").push(error.to_string()));
    })
    .create()
}

#[laravel::test(app = create_failing_reported)]
async fn a_transport_failure_is_reported(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 10:00:00"));
    let _http = laravel::http::client::fake().with("*", laravel::http::client::response().status(500).body("down"));
    let ann = common::user("Ann").await?;
    notifications()
        .await?
        .send(SendNotification::new("security.login", r(&ann)))
        .await?;
    assert_eq!(deliveries().await?.remove(0).status, DeliveryStatus::Pending);
    assert_ne!(REPORTED.lock().expect("lock").len(), 0, "the failure was reported");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn queued_mail_renders_in_the_app_locale_not_the_dispatchers(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    // The dispatcher reads Slovak; Ann has no preference, so her queued mail is in `APP_LOCALE`.
    package_toolkit_for_rust_laravel::locale::set("sk");
    notifications()
        .await?
        .send(SendNotification::new("security.login", r(&ann)))
        .await?;
    mail.assert_sent_where::<NotificationMail>(|sent| {
        sent.has_to("ann@example.test") && sent.text().is_some_and(|text| text.contains("Hello Ann"))
    });
    Ok(())
}

fn create_huge_windows() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_LIST_UNSUBSCRIBE", "true"),
        ("NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL", "P100000Y"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT", "true"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX", "5"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_PER", "P100000Y"),
    ])
}

#[laravel::test(app = create_huge_windows)]
async fn huge_configured_windows_saturate_instead_of_overflowing(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    mail.assert_sent_where::<NotificationMail>(|sent| sent.headers().iter().any(|(key, _)| key == "List-Unsubscribe"));
    Ok(())
}
