//! Preferences: mutes, categories, mandatory and locked channels, quiet hours, timezones,
//! digests, batch updates and the matrix.

mod common;

use std::collections::BTreeMap;

use laravel::model::create;
use laravel::testing::prelude::*;
use notifications_for_rust_laravel::enums::{DigestFrequency, MailOutcome};
use notifications_for_rust_laravel::preferences::PreferencesUpdate;
use notifications_for_rust_laravel::time::QuietHours;
use notifications_for_rust_laravel::{Channel, NotificationsError, SendNotification, notifications, preferences};

use common::{User, at, r};

fn update() -> PreferencesUpdate {
    PreferencesUpdate {
        channels: BTreeMap::new(),
        categories: BTreeMap::new(),
        digest: None,
        quiet_hours: None,
        timezone: None,
    }
}

fn channels(entries: &[(&str, &str, bool)]) -> BTreeMap<String, BTreeMap<String, bool>> {
    let mut map: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
    for (key, channel, on) in entries {
        map.entry((*key).to_owned())
            .or_default()
            .insert((*channel).to_owned(), *on);
    }
    map
}

#[laravel::test(app = common::create)]
async fn a_mute_switches_mail_off_and_keeps_the_inbox(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let prefs = preferences(r(&ann));
    prefs.mute("news.update", None).await?;
    assert!(!prefs.enabled("news.update", Channel::Mail).await?);
    assert!(prefs.enabled("news.update", Channel::Inbox).await?);
    prefs.unmute("news.update", None).await?;
    assert!(prefs.enabled("news.update", Channel::Mail).await?);

    // The inbox is locked unless configured otherwise.
    let error = prefs.mute("news.update", Some(Channel::Inbox)).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::ChannelLocked { .. })),
        "{error:?}"
    );
    // A channel the type lacks.
    let error = prefs.set("team.joined", Channel::Mail, false).await.map(|_| ());
    assert!(error.is_err());
    // An inbox-only type has nothing to mute.
    let error = prefs.mute("team.joined", None).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::NothingToMute { .. })),
        "{error:?}"
    );
    let error = prefs.mute("nope", None).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::UnknownType { .. })),
        "{error:?}"
    );
    Ok(())
}

fn create_mutable() -> Application {
    common::create_with(&[("NOTIFICATIONS_PREFERENCES_INBOX_MUTABLE", "true")])
}

#[laravel::test(app = create_mutable)]
async fn the_inbox_can_be_muted_when_configured(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    preferences(r(&ann)).mute("news.update", Some(Channel::Inbox)).await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("news.update", r(&ann)).with("n", 1))
        .await?;
    assert_eq!(result.outcomes[0].inbox.as_str(), "muted");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_type_override_beats_a_category_override_and_mandatory_types_stay_on(
    app: Application,
) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let prefs = preferences(r(&ann));
    prefs.mute_category("tasks", Some(Channel::Mail)).await?;
    assert!(!prefs.enabled("tasks.due", Channel::Mail).await?);
    prefs.set("tasks.due", Channel::Mail, true).await?;
    assert!(prefs.enabled("tasks.due", Channel::Mail).await?);
    prefs.unmute_category("tasks", Some(Channel::Mail)).await?;
    // A category mute never reaches a mandatory type.
    prefs.mute_category("security", None).await?;
    assert!(prefs.enabled("security.login", Channel::Mail).await?);
    let error = prefs.mute_category("nope", None).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::UnknownCategory { .. })),
        "{error:?}"
    );
    let error = prefs.mute_category("tasks", Some(Channel::Inbox)).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::CategoryChannelLocked { .. })),
        "{error:?}"
    );
    prefs.reset().await?;
    assert!(prefs.enabled("tasks.due", Channel::Mail).await?);
    assert!(
        !prefs.enabled("golden.task_assigned", Channel::Mail).await?,
        "the opt-in default"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn quiet_hours_timezones_and_digests_are_stored_and_validated(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let prefs = preferences(r(&ann));
    prefs.quiet_hours(Some(("22:00", "07:00"))).await?;
    assert_eq!(prefs.quiet_hours_preference().await?, QuietHours::new("22:00", "07:00"));
    prefs.quiet_hours(None).await?;
    assert_eq!(prefs.quiet_hours_preference().await?, None);
    let error = prefs.quiet_hours(Some(("25:00", "07:00"))).await.map(|_| ());
    assert!(
        matches!(
            error,
            Err(NotificationsError::InvalidQuietHours | NotificationsError::InvalidTime { .. })
        ),
        "{error:?}"
    );
    let error = prefs.quiet_hours(Some(("07:00", "07:00"))).await.map(|_| ());
    assert!(error.is_err());

    prefs.timezone(Some("Europe/Bratislava")).await?;
    assert_eq!(prefs.resolved_timezone().await?, "Europe/Bratislava");
    let error = prefs.timezone(Some("Mars/Base")).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::InvalidTimezone { .. })),
        "{error:?}"
    );
    prefs.timezone(None).await?;
    assert_eq!(prefs.resolved_timezone().await?, "UTC");

    prefs.digest(DigestFrequency::Weekly, Some("09:00")).await?;
    let digest = prefs.digest_preference().await?;
    assert_eq!(digest.frequency, DigestFrequency::Weekly);
    assert_eq!(digest.time.as_deref(), Some("09:00"));
    let error = prefs.digest(DigestFrequency::Daily, Some("9am")).await.map(|_| ());
    assert!(
        matches!(error, Err(NotificationsError::InvalidTime { .. })),
        "{error:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_timezone_falls_back_to_the_model_then_the_app(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = create!(User {
        name: Some("Ann".to_owned()),
        timezone: Some("America/New_York".to_owned())
    })
    .await?;
    assert_eq!(preferences(r(&ann)).resolved_timezone().await?, "America/New_York");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_batch_update_applies_as_a_whole_or_not_at_all(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let prefs = preferences(r(&ann));
    let mut good = update();
    good.channels = channels(&[("tasks.due", "mail", false)]);
    good.categories = channels(&[("news", "mail", false)]);
    good.digest = Some(notifications_for_rust_laravel::preferences::DigestPreferenceData {
        frequency: DigestFrequency::Daily,
        time: Some("07:30".to_owned()),
    });
    good.quiet_hours = Some(QuietHours::new("22:00", "06:00"));
    good.timezone = Some(Some("Europe/Bratislava".to_owned()));
    prefs.update(&good).await?;
    assert!(!prefs.enabled("tasks.due", Channel::Mail).await?);
    assert!(!prefs.enabled("news.update", Channel::Mail).await?);

    let mut bad = update();
    bad.channels = channels(&[("tasks.commented", "mail", false), ("security.login", "mail", false)]);
    bad.timezone = Some(Some("Mars/Base".to_owned()));
    let problems = notifications_for_rust_laravel::preferences::problems(
        &bad,
        &notifications_for_rust_laravel::types::TypeRegistry::current().await,
        &notifications_for_rust_laravel::NotificationsConfig::current(),
    );
    assert!(
        problems
            .iter()
            .any(|(field, _)| field == "channels.security.login.mail"),
        "{problems:?}"
    );
    assert!(prefs.update(&bad).await.is_err());
    assert!(
        prefs.enabled("tasks.commented", Channel::Mail).await?,
        "nothing written"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_matrix_lists_every_type_with_locked_channels(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let matrix = preferences(r(&ann)).matrix().await?;
    let security = matrix
        .iter()
        .find(|row| row.kind.key == "security.login")
        .expect("the row");
    assert!(security.channels.iter().all(|channel| channel.enabled));
    let overview = preferences(r(&ann)).overview().await?;
    assert_eq!(overview.timezone, "UTC");
    assert_eq!(overview.digest.frequency, DigestFrequency::Off);
    let json = notifications_for_rust_laravel::resources::preferences(&overview);
    assert!(json["types"].as_array().is_some_and(|types| !types.is_empty()));
    assert!(!json.to_string().contains('\\'));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn changed_quiet_hours_re_time_held_mail(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 23:00:00"));
    let _mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let task = common::task("T", None, None).await?;
    preferences(r(&ann)).quiet_hours(Some(("22:00", "07:00"))).await?;
    notifications()
        .await?
        .send(SendNotification::new("tasks.due", r(&ann)).about(r(&task)))
        .await?;
    preferences(r(&ann)).quiet_hours(Some(("22:00", "05:00"))).await?;
    let row = notifications_for_rust_laravel::models::NotificationDelivery::query()
        .first()
        .await?
        .expect("a delivery");
    assert_eq!(row.send_after, Some(at("2026-03-29 05:00:00")));
    Ok(())
}

fn create_digesting() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_DIGEST_DEFAULT", "daily"),
        ("NOTIFICATIONS_DIGEST_TIME", "08:00"),
    ])
}

#[laravel::test(app = create_digesting)]
async fn low_priority_mail_batches_into_one_daily_digest(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let jana = create!(User {
        name: Some("Jana".to_owned()),
        email: Some("jana@example.test".to_owned()),
        locale: Some("sk".to_owned()),
    })
    .await?;
    let api = notifications().await?;
    for n in 1..=3 {
        let result = api
            .send(SendNotification::new("news.update", vec![r(&ann), r(&jana)]).with("n", n))
            .await?;
        assert_eq!(result.mail(MailOutcome::Digest).len(), 2);
    }
    // The inbox has them at once.
    assert_eq!(notifications_for_rust_laravel::inbox(r(&ann)).unread_count().await?, 3);
    mail.assert_nothing_sent();

    let preview = notifications_for_rust_laravel::NotificationsManager
        .preview_digest(&r(&ann))
        .await?
        .expect("a digest");
    assert!(preview.text().contains("Update 3"));

    app.travel_to(at("2026-03-28 08:00:00"));
    assert_eq!(api.send_due_digests().await?, 2);
    mail.assert_sent_times::<notifications_for_rust_laravel::mail::NotificationMail>(2);
    mail.assert_sent_where::<notifications_for_rust_laravel::mail::NotificationMail>(|sent| {
        sent.has_to("ann@example.test")
            && sent
                .text()
                .is_some_and(|text| text.contains("Update 1") && text.contains("Update 3"))
    });
    // A second sweep sends nothing.
    assert_eq!(api.send_due_digests().await?, 0);
    mail.assert_sent_times::<notifications_for_rust_laravel::mail::NotificationMail>(2);
    Ok(())
}

#[laravel::test(app = create_digesting)]
async fn switching_digests_off_flushes_pending_items(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let api = notifications().await?;
    api.send(SendNotification::new("news.update", r(&ann)).with("n", 1))
        .await?;
    preferences(r(&ann)).digest(DigestFrequency::Weekly, None).await?;
    let row = notifications_for_rust_laravel::models::NotificationDelivery::query()
        .first()
        .await?
        .expect("a delivery");
    assert!(
        row.digest_period.as_deref().is_some_and(|period| period.contains("-W")),
        "{row:?}"
    );
    preferences(r(&ann)).digest(DigestFrequency::Off, None).await?;
    api.sweep(None).await?;
    mail.assert_sent_times::<notifications_for_rust_laravel::mail::NotificationMail>(1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_preferences_write_in_a_host_transaction_holds_the_lock_until_the_commit(
    app: Application,
) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let name = format!(
        "notifications:prefs:{}",
        notifications_for_rust_laravel::keys::digest(&format!("User:{}", ann.id))
    );
    let reference = r(&ann);
    let held = name.clone();
    laravel::db::transaction(async move |_| {
        let prefs = preferences(reference);
        prefs.mute("news.update", None).await?;
        let probe = laravel::cache::lock(&held, 10.seconds())?;
        assert!(!probe.acquire().await?, "the lock is held until the host commits");
        // A second write of the same user in the same transaction re-enters it.
        prefs.unmute("news.update", None).await?;
        Ok(())
    })
    .await?;
    let probe = laravel::cache::lock(&name, 10.seconds())?;
    assert!(probe.acquire().await?, "released after the commit");
    probe.release().await?;
    Ok(())
}
