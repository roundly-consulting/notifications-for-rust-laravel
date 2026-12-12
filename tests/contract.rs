//! The PHP twin's contract fixtures: the schema, the keys, the time math, the mail lines (en, sk),
//! the wire resources and stored values, and a PHP-issued unsubscribe token.

// The PHP fixtures are bigint-keyed: the database checks run in the default build only.
#![cfg_attr(
    not(all(
        user_keys = "bigint",
        subject_keys = "bigint",
        context_keys = "bigint",
        primary_ids = "bigint"
    )),
    allow(unused_imports, dead_code)
)]

mod common;

use laravel::db;
use laravel::model::create;
use laravel::testing::prelude::*;
use notifications_for_rust_laravel::host::host;
use notifications_for_rust_laravel::time::{self, Duration, QuietHours, digest_slot, due_at, flush_period, zone};
use notifications_for_rust_laravel::types::TypeRegistry;
use notifications_for_rust_laravel::{
    Channel, DigestFrequency, NotificationPayload, NotificationsConfig, Recipients, Reminder, SendNotification, keys,
    mail, notifications, resources,
};
use package_toolkit_for_rust_laravel::locale;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use common::{User, at, r};

const PHP_USER: &str = "RoundlyConsulting\\Notifications\\Tests\\Fixtures\\App\\Models\\User";

fn sqlite() -> laravel::Result<bool> {
    Ok(db::default_connection()?.driver() == db::Driver::Sqlite)
}

fn golden(name: &str) -> Value {
    testing_for_rust_laravel::goldens::json(common::DIR, &format!("contract/{name}"))
}

fn assert_golden(name: &str, actual: &Value) -> laravel::Result<()> {
    if sqlite()? {
        testing_for_rust_laravel::goldens::assert_bytes_match(
            common::DIR,
            &format!("contract/{name}"),
            common::php_json(actual).as_bytes(),
        );
    } else {
        testing_for_rust_laravel::goldens::assert_json_matches(common::DIR, &format!("contract/{name}"), actual);
    }
    Ok(())
}

fn format(value: laravel::time::Timestamp) -> String {
    time::format_utc(value)
}

#[cfg(all(
    user_keys = "bigint",
    subject_keys = "bigint",
    context_keys = "bigint",
    primary_ids = "bigint"
))]
#[laravel::test(app = common::create)]
async fn the_schema_matches_the_php_twin(app: Application) -> laravel::Result<()> {
    let _ = &app;
    if !sqlite()? {
        return Ok(());
    }
    testing_for_rust_laravel::schema::assert_matches_golden(
        common::DIR,
        "contract/schema.sqlite.json",
        &[
            "notification_deliveries",
            "notification_digest_runs",
            "notification_inbox_items",
            "notification_receipts",
            "notification_reminders",
        ],
    )
    .await
}

#[test]
fn the_keys_match_the_php_twin() {
    let expected = golden("keys.json");
    let identity = format!("{PHP_USER}:5");
    let mut sends = Vec::new();
    for (kind, subject, context, level) in [
        ("task.assigned", None, None, 0),
        ("task.assigned", Some("contract:7"), Some("board-3"), 0),
        ("task.assigned", Some("contract:7"), Some("board-3"), 2),
        ("čaj.☕", Some("x|y"), None, 1),
    ] {
        let lane = keys::lane(level);
        sends.push(json!({
            "recipient": identity,
            "type": kind,
            "subject": subject,
            "context": context,
            "level": level,
            "lane": lane,
            "collapse": keys::collapse(&identity, kind, subject, context, &lane),
            "dedupe": keys::dedupe(&identity, kind, subject, context, &lane),
        }));
    }
    let receipts: Vec<Value> = ["order-1", "fanout:01J0000000000000000000000|5", "ž"]
        .iter()
        .map(|key| json!({"key": key, "digest": keys::receipt(key)}))
        .collect();
    let reminders: Vec<Value> = [
        ("contract:7", "contract.expiring", "expires_at:before", Some("-P7D")),
        ("contract:7", "contract.expiring", "scheduled:every", None),
        ("contract:7", "contract.expiring", "at:2026-05-01 09:00:00", Some("to:user:5")),
    ]
    .iter()
    .map(|(subject, kind, rule, offset)| {
        json!({"input": [subject, kind, rule, offset], "digest": keys::reminder(subject, kind, rule, *offset)})
    })
    .collect();
    let escalations: Vec<Value> = [1, 2]
        .iter()
        .map(|level| json!({"parent": "abc", "level": level, "digest": keys::escalation("abc", *level)}))
        .collect();
    let digests: Vec<Value> = ["user:5", "board-3", ""]
        .iter()
        .map(|value| json!({"value": value, "digest": keys::digest(value)}))
        .collect();
    let actual = json!({"sends": sends, "receipts": receipts, "reminders": reminders, "escalations": escalations, "digests": digests});
    assert_eq!(actual, expected);
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/keys.json",
        common::php_json(&actual).as_bytes(),
    );
}

// One block per section of the PHP twin's time.json, in its order.
#[allow(clippy::too_many_lines)]
#[test]
fn the_time_math_matches_the_php_twin() {
    let app_zone = zone("Europe/Bratislava").expect("a zone");
    let mut due = Vec::new();
    for (anchor, offset) in [
        ("2026-03-31 07:00:00", "-P1M"),
        ("2026-03-31 07:00:00", "P1M"),
        ("2026-01-31 07:00:00", "P1M1D"),
        ("2026-04-02 07:00:00", "-P7D"),
        ("2026-03-30 07:00:00", "-PT36H"),
        ("2026-10-26 08:00:00", "-P1DT2H"),
        ("2024-02-29 12:00:00", "P1Y"),
        ("2026-06-01 00:00:00", "P2W"),
        ("2026-06-01 00:00:00", "PT0S"),
    ] {
        due.push(json!({"anchor": anchor, "offset": offset, "due": format(due_at(at(anchor), offset, &app_zone))}));
    }
    let mut repeating = Vec::new();
    for (every, starting, anchor, after) in [
        ("P1D", None, "2026-03-20 08:00:00", "2026-03-20 08:00:00"),
        ("P1D", None, "2026-03-20 08:00:00", "2026-04-02 09:30:00"),
        ("P1M", Some("P10D"), "2026-01-31 10:00:00", "2026-01-31 10:00:00"),
        ("P1M", Some("P10D"), "2026-01-31 10:00:00", "2026-05-15 00:00:00"),
        ("PT4H", Some("PT0S"), "2026-03-29 00:00:00", "2026-03-29 05:00:00"),
        ("P1W", None, "2026-10-01 06:00:00", "2026-11-03 06:00:00"),
    ] {
        let mut rule = Reminder::every(every);
        if let Some(starting) = starting {
            rule = rule.starting_after(starting);
        }
        let repeat = rule.repeat().expect("a repeating rule");
        repeating.push(json!({
            "every": every,
            "starting_after": starting,
            "interval": rule.interval(),
            "anchor": anchor,
            "after": after,
            "next_due": format(repeat.next_due(at(anchor), at(after), &app_zone)),
            "next_snoozed": format(repeat.next_snoozed(at(anchor), at(after), &app_zone)),
        }));
    }
    let mut quiet = Vec::new();
    for (now, timezone, start, end) in [
        ("2026-03-28 21:30:00", "Europe/Bratislava", "22:00", "07:00"),
        ("2026-03-28 22:30:00", "Europe/Bratislava", "22:00", "07:00"),
        ("2026-03-29 03:00:00", "Europe/Bratislava", "22:00", "07:00"),
        ("2026-06-01 12:00:00", "America/New_York", "08:00", "17:00"),
        ("2026-06-01 22:00:00", "America/New_York", "08:00", "17:00"),
    ] {
        let hours = QuietHours::new(start, end).expect("quiet hours");
        let tz = zone(timezone).expect("a zone");
        quiet.push(json!({
            "now": now,
            "timezone": timezone,
            "start": start,
            "end": end,
            "quiet": hours.is_quiet(at(now), &tz),
            "after": format(QuietHours::after(Some(&hours), at(now), &tz)),
        }));
    }
    let mut digests = Vec::new();
    for (now, timezone, frequency, slot, quiet_hours) in [
        ("2026-03-28 06:00:00", "Europe/Bratislava", "daily", "08:00", None),
        ("2026-03-28 08:00:00", "Europe/Bratislava", "daily", "08:00", None),
        ("2026-03-28 08:00:00", "Europe/Bratislava", "daily", "02:30", None),
        ("2026-03-30 05:00:00", "Europe/Bratislava", "weekly", "08:00", None),
        ("2026-03-30 07:00:00", "Europe/Bratislava", "weekly", "08:00", None),
        ("2026-12-31 12:00:00", "UTC", "weekly", "09:00", None),
        ("2026-06-01 06:00:00", "UTC", "daily", "23:00", Some(("22:00", "07:00"))),
    ] {
        let hours = quiet_hours.and_then(|(start, end)| QuietHours::new(start, end));
        let (due, period) = digest_slot(
            at(now),
            &zone(timezone).expect("a zone"),
            frequency == "weekly",
            slot,
            laravel::time::civil::Weekday::Monday,
            hours.as_ref(),
        );
        digests.push(json!({
            "now": now,
            "timezone": timezone,
            "frequency": frequency,
            "time": slot,
            "quiet_hours": quiet_hours.map(|(start, end)| vec![start, end]),
            "due": format(due),
            "period": period,
        }));
    }
    let durations: Vec<Value> = [
        "P1D",
        "PT10M",
        "P1W",
        "P1Y2M3DT4H5M6S",
        "10 minutes",
        "2 days",
        "PT0S",
        "nope",
        "-P1D",
        "P",
    ]
    .iter()
    .map(|value| {
        let lenient = Duration::lenient(value);
        json!({
            "value": value,
            "iso": Duration::iso(value).map(|duration| duration.to_iso()),
            "lenient": lenient.map(|duration| duration.to_iso()),
            "seconds": lenient.map(|duration| duration.total_seconds()),
        })
    })
    .collect();
    let actual = json!({
        "app_timezone": "Europe/Bratislava",
        "due_at": due,
        "repeating": repeating,
        "quiet_hours": quiet,
        "digest_slots": digests,
        "durations": durations,
        "flush_period": flush_period(at("2026-03-28 06:07:59")),
    });
    assert_eq!(actual, golden("time.json"));
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/time.json",
        common::php_json(&actual).as_bytes(),
    );
}

fn create_mail() -> Application {
    common::create_with(&[(
        "NOTIFICATIONS_PREFERENCES_URL",
        "https://app.test/settings/notifications",
    )])
}

fn lines(content: &notifications_for_rust_laravel::types::MailContent) -> Value {
    json!({
        "subject": content.subject,
        "greeting": content.greeting,
        "intro": content.intro,
        "action": content.action.as_ref().map(|(text, url)| json!({"text": text, "url": url})),
        "outro": content.outro,
    })
}

#[cfg(all(
    user_keys = "bigint",
    subject_keys = "bigint",
    context_keys = "bigint",
    primary_ids = "bigint"
))]
#[laravel::test(app = create_mail)]
async fn the_mail_lines_match_the_php_twin(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let named = create!(User {
        id: 5,
        name: Some("Ann".to_owned()),
        email: Some("ann@example.test".to_owned())
    })
    .await?;
    let anonymous = create!(User {
        id: 6,
        name: Some("  ".to_owned()),
        email: Some("anon@example.test".to_owned())
    })
    .await?;
    let kind = TypeRegistry::current().await.find("golden.task_assigned")?;
    let config = NotificationsConfig::current();
    let when = at("2026-03-28 06:00:00");
    let payload = |recipient: &User, data: Value, count: i64| NotificationPayload {
        kind: "golden.task_assigned".to_owned(),
        recipient: host(recipient.clone()),
        subject: None,
        subject_key: None,
        actor: None,
        context: None,
        data: data.as_object().cloned().unwrap_or_default(),
        count,
        first_at: when,
        last_at: when,
        channel: Channel::Mail,
        escalated: false,
        reminder: None,
    };
    let mut out = Map::new();
    for language in ["en", "sk"] {
        locale::set(language);
        out.insert(
            language.to_owned(),
            json!({
                "single": lines(&mail::typed(kind.as_ref(), &payload(&named, json!({"task": "T-1", "note": "Due Friday"}), 1), &config)),
                "folded": lines(&mail::typed(kind.as_ref(), &payload(&named, json!({"task": "T-2"}), 4), &config)),
                "anonymous": lines(&mail::typed(kind.as_ref(), &payload(&anonymous, json!({"task": "T-3"}), 2), &config)),
            }),
        );
    }
    locale::set("en");
    assert_golden("mail.json", &Value::Object(out))
}

#[cfg(all(
    user_keys = "bigint",
    subject_keys = "bigint",
    context_keys = "bigint",
    primary_ids = "bigint"
))]
#[laravel::test(app = common::create)]
async fn the_wire_formats_match_the_php_twin(app: Application) -> laravel::Result<()> {
    app.travel_to(at("2026-03-28 06:00:00"));
    let user = create!(User {
        id: 5,
        name: Some("Ann".to_owned()),
        email: Some("ann@example.test".to_owned())
    })
    .await?;
    let actor = create!(User {
        id: 9,
        name: Some("Bob".to_owned()),
        email: Some("bob@example.test".to_owned())
    })
    .await?;
    let api = notifications().await?;
    for data in [json!({"task": "T-1", "note": "Due Friday"}), json!({"task": "T-1"})] {
        api.send(
            SendNotification::new("golden.task_assigned", r(&user))
                .by(r(&actor))
                .in_context("board-3")
                .data(data.as_object().cloned().unwrap_or_default()),
        )
        .await?;
    }
    let inbox = notifications_for_rust_laravel::inbox(r(&user));
    let item = inbox.first().await?.expect("an item");
    let preferences = notifications_for_rust_laravel::preferences(r(&user));
    preferences.set("golden.task_assigned", Channel::Mail, true).await?;
    preferences.mute_category("security", Some(Channel::Mail)).await?;
    preferences.digest(DigestFrequency::Daily, Some("07:30")).await?;
    preferences.quiet_hours(Some(("22:00", "07:00"))).await?;
    preferences.timezone(Some("Europe/Bratislava")).await?;
    let mut overview = preferences.overview().await?;
    overview.rows.retain(|row| row.kind.key == "golden.task_assigned");
    let definition = TypeRegistry::current()
        .await
        .definitions()
        .into_iter()
        .find(|kind| kind.key == "golden.task_assigned")
        .expect("the type");
    let viewer = host(user.clone());
    let mut rendered = Map::new();
    for language in ["en", "sk"] {
        locale::set(language);
        rendered.insert(
            language.to_owned(),
            json!({
                "inbox_item": resources::inbox_item(&item, Some(&viewer)).await?,
                "counts": resources::counts(&inbox.counts().await?),
                "type": resources::kind(&definition),
                "preferences": resources::preferences(&overview),
            }),
        );
    }
    locale::set("en");
    let mut stored = Map::new();
    for key in [
        "notifications.channels",
        "notifications.digest",
        "notifications.quiet_hours",
        "notifications.timezone",
    ] {
        let value: Option<Option<String>> = db::table("options")
            .filter(db::col("key").eq(key))
            .value::<Option<String>>(db::col("value"))
            .await?;
        stored.insert(key.to_owned(), json!(value.flatten()));
    }
    let php = |id: i64| ModelRef::new(PHP_USER, id);
    let mut on_call = Map::new();
    on_call.insert("team".into(), json!("ops"));
    on_call.insert("levels".into(), json!([1, 2]));
    let specs = vec![
        Recipients::users([php(5), php(9)]).to_stored()?,
        Recipients::role(php(5), "approver").to_stored()?,
        Recipients::members(php(5)).to_stored()?,
        Recipients::owner(None).to_stored()?,
        Recipients::owner(Some("manager")).to_stored()?,
        Recipients::using("on-call", on_call).to_stored()?,
        Recipients::merge([Recipients::users([php(5)]), Recipients::owner(None)]).to_stored()?,
    ];
    let actual = json!({"resources": rendered, "stored_options": stored, "recipient_specs": specs});
    assert_golden("wire.json", &actual)
}

fn create_unsubscribe() -> Application {
    common::create_with(&[
        ("NOTIFICATIONS_LIST_UNSUBSCRIBE", "true"),
        ("NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL", "P30D"),
    ])
}

// `#[laravel::test]` runs async functions only; this one needs the app but awaits nothing.
#[allow(clippy::unused_async)]
#[cfg(all(
    user_keys = "bigint",
    subject_keys = "bigint",
    context_keys = "bigint",
    primary_ids = "bigint"
))]
#[laravel::test(app = create_unsubscribe)]
async fn a_php_issued_unsubscribe_token_reads_back(app: Application) -> laravel::Result<()> {
    let fixture = golden("unsubscribe.json");
    app.travel_to(at("2026-03-28 06:00:00"));
    let token = fixture["token"].as_str().expect("a token");
    let claim = mail::read_token(token)?;
    assert_eq!(claim.kind, "golden.task_assigned");
    assert_eq!(claim.recipient, ModelRef::new(PHP_USER, 5));

    // A token the Rust side issues carries the same payload.
    let issued = mail::issue_token(
        &ModelRef::new(PHP_USER, 5),
        "golden.task_assigned",
        &NotificationsConfig::current(),
    )?;
    let mut encrypted = issued.replace('-', "+").replace('_', "/");
    encrypted.push_str(&"=".repeat((4 - encrypted.len() % 4) % 4));
    let payload: Value = serde_json::from_str(&laravel::crypt::decrypt_string(&encrypted)?)?;
    assert_eq!(payload, fixture["payload"]);

    // Tampered and expired tokens fail.
    let mut tampered = token.to_owned();
    tampered.replace_range(10..11, if &token[10..11] == "A" { "B" } else { "A" });
    assert!(mail::read_token(&tampered).is_err());
    app.travel_to(at("2026-05-01 06:00:00"));
    assert!(mail::read_token(token).is_err());
    Ok(())
}
