//! The rest of the public surface: factories, every error's code, status and message (en, sk),
//! a hand-written type on the trait's defaults, and the recipient specs' edge cases.

mod common;

use laravel::testing::prelude::*;
use notifications_for_rust_laravel::error::TypeProblem;
use notifications_for_rust_laravel::models::{
    DigestRun, InboxItem, NotificationDelivery, NotificationReceipt, NotificationReminder,
};
use notifications_for_rust_laravel::recipients::Recipients;
use notifications_for_rust_laravel::types::{NotificationPayload, NotificationType};
use notifications_for_rust_laravel::{
    NotificationsError, NotificationsServiceProvider, ReceivesNotifications, SendNotification, async_trait,
    notifications,
};
use package_toolkit_for_rust_laravel::locale;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};

use common::r;

#[laravel::test(app = common::create)]
async fn every_model_has_a_factory(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let item = InboxItem::factory()
        .for_recipient(&r(&ann))
        .read()
        .archived()
        .create()
        .await?;
    assert!(item.is_read() && item.is_archived());
    assert_eq!(item.recipient(), r(&ann));
    assert_eq!(item.subject(), None);
    assert_eq!(item.actor(), None);
    assert_eq!(item.context_reference(), None);
    assert!(item.data_map().is_empty());
    let delivery = NotificationDelivery::factory()
        .for_recipient(&r(&ann))
        .sent()
        .create()
        .await?;
    assert_eq!(delivery.recipient(), r(&ann));
    assert!(delivery.subject().is_none() && delivery.actor().is_none() && delivery.data_map().is_empty());
    let run = DigestRun::factory().create().await?;
    assert_eq!(run.recipient().kind, "user");
    let receipt = NotificationReceipt::factory().create().await?;
    let reminder = NotificationReminder::factory().create().await?;
    assert_eq!(reminder.subject().kind, "subject");
    assert!(reminder.recipient().is_none() && reminder.data_map().is_empty());
    for value in [
        serde_json::to_value(&item)?,
        serde_json::to_value(&delivery)?,
        serde_json::to_value(&run)?,
        serde_json::to_value(&receipt)?,
        serde_json::to_value(&reminder)?,
    ] {
        assert!(value.is_object());
    }
    assert_eq!(InboxItem::live().count().await?, 1);
    assert_eq!(NotificationDelivery::live().count().await?, 1);
    assert_eq!(NotificationReminder::live().count().await?, 1);
    Ok(())
}

fn every_error() -> Vec<NotificationsError> {
    let s = |value: &str| value.to_owned();
    vec![
        NotificationsError::UnknownType { kind: s("a") },
        NotificationsError::UnknownCategory { category: s("c") },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Key,
            category: None,
        },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Category,
            category: Some(s("c")),
        },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Digestible,
            category: None,
        },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Window,
            category: None,
        },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Channels,
            category: None,
        },
        NotificationsError::InvalidType {
            kind: s("a"),
            problem: TypeProblem::Subject,
            category: None,
        },
        NotificationsError::DuplicateType {
            kind: s("a"),
            first: s("A"),
            second: s("B"),
        },
        NotificationsError::InvalidSubject {
            kind: s("a"),
            expected: s("Task"),
            given: s("User"),
        },
        NotificationsError::UnexpectedSubject {
            kind: s("a"),
            given: s("User"),
        },
        NotificationsError::SubjectRequired { kind: s("a") },
        NotificationsError::InvalidReminder {
            kind: s("a"),
            reason: s("r"),
        },
        NotificationsError::InvalidRepeat { reason: s("r") },
        NotificationsError::InvalidSnooze {
            kind: s("a"),
            reason: s("r"),
        },
        NotificationsError::InvalidEscalationType {
            kind: s("a"),
            escalation: s("b"),
        },
        NotificationsError::InvalidEscalationDelay { value: s("x") },
        NotificationsError::InvalidRecipient { given: s("x") },
        NotificationsError::InvalidData { path: s("x") },
        NotificationsError::DataTooLarge { bytes: 2, max: 1 },
        NotificationsError::InvalidContext,
        NotificationsError::UnknownChannel { channel: s("sms") },
        NotificationsError::MandatoryNotification { kind: s("a") },
        NotificationsError::ChannelLocked {
            kind: s("a"),
            channel: s("inbox"),
        },
        NotificationsError::CategoryChannelLocked {
            category: s("c"),
            channel: s("inbox"),
        },
        NotificationsError::NothingToMute { kind: s("a") },
        NotificationsError::InvalidTimezone { value: s("x") },
        NotificationsError::InvalidQuietHours,
        NotificationsError::InvalidTime { value: s("x") },
        NotificationsError::PreferencesLocked,
        NotificationsError::UnresolvableRecipients { group: s("Team") },
        NotificationsError::MissingAccessCheck {
            kind: s("a"),
            subject: s("Task"),
        },
        NotificationsError::UnstorableRecipients,
        NotificationsError::UnstorableResolver { resolver: s("x") },
        NotificationsError::InvalidUnsubscribeToken,
        NotificationsError::InboxItemNotFound,
        NotificationsError::NoOwner { subject: s("Task") },
        NotificationsError::NoOwnerSubject,
        NotificationsError::InvalidConfiguration(s("X")),
    ]
}

// `#[laravel::test]` runs async functions only; the translations need the app.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn every_error_has_a_code_a_status_and_a_message_in_both_languages(app: Application) -> laravel::Result<()> {
    let _ = &app;
    for error in every_error() {
        assert_ne!(error.code(), "");
        assert!((400..600).contains(&error.http_status()), "{error:?}");
        locale::set("en");
        let english = error.to_string();
        locale::set("sk");
        let slovak = error.to_string();
        assert!(!english.is_empty() && !slovak.is_empty(), "{error:?}");
        assert!(!english.contains("exceptions."), "{english}");
    }
    locale::set("en");
    let framework = NotificationsError::lift(laravel::abort(laravel::http::StatusCode::CONFLICT));
    assert_eq!(framework.http_status(), 500);
    let error: laravel::Error = NotificationsError::InboxItemNotFound.into();
    assert_eq!(error.status().as_u16(), 404);
    Ok(())
}

/// A type written by hand, on the trait's defaults.
struct Plain;

#[async_trait]
impl NotificationType for Plain {
    fn key(&self) -> &'static str {
        "plain.notice"
    }

    fn title(&self, _payload: &NotificationPayload) -> String {
        "Plain".to_owned()
    }
}

fn create_plain() -> Application {
    common::configure_with(common::provider().kind(Plain), &[]).create()
}

#[laravel::test(app = create_plain)]
async fn a_hand_written_type_runs_on_the_defaults(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mail = laravel::mail::fake();
    let ann = common::user("Ann").await?;
    let result = notifications()
        .await?
        .send(SendNotification::new("plain.notice", r(&ann)))
        .await?;
    assert_eq!(result.outcomes.len(), 1);
    let item = ann.inbox().first().await?.expect("an item");
    assert_eq!(item.title, "Plain");
    assert_eq!(item.category, "general");
    mail.assert_sent::<notifications_for_rust_laravel::mail::NotificationMail>();
    assert_eq!(Plain.label(), "Plain Notice");
    assert!(Plain.description().is_none());
    assert!(!Plain.mandatory() && !Plain.digestible() && !Plain.notify_actor());
    assert!(Plain.window().is_none() && Plain.mail_strategy().is_none() && Plain.subject().is_none());
    assert!(Plain.reminders().is_empty());
    let definition = notifications_for_rust_laravel::types::TypeRegistry::current()
        .await
        .definitions()
        .into_iter()
        .find(|kind| kind.key == "plain.notice")
        .expect("the definition");
    assert_eq!(definition.category, "general");
    Ok(())
}

#[test]
fn recipient_specs_round_trip_and_refuse_what_cannot_be_stored() {
    let mut args = Map::new();
    args.insert("team".into(), json!("ops"));
    for spec in [
        Recipients::users([ModelRef::new("User", 5)]),
        Recipients::role(ModelRef::new("Team", 1), "approver"),
        Recipients::members(ModelRef::new("Team", 1)),
        Recipients::owner(None),
        Recipients::owner(Some("manager")),
        Recipients::using("on-call", args.clone()),
        Recipients::merge([Recipients::owner(None), Recipients::users([ModelRef::new("User", 5)])]),
    ] {
        let stored = spec.to_stored().expect("storable");
        assert_eq!(Recipients::from_stored(&stored), spec, "{stored}");
        assert!(spec.storable());
        assert_ne!(format!("{spec:?}"), "");
    }
    let closure = Recipients::resolve_with(|_| Box::pin(async { Ok(vec![ModelRef::new("User", 5)]) }));
    assert!(!closure.storable());
    assert!(closure.to_stored().is_err());
    assert_eq!(format!("{closure:?}"), "Recipients::Closure");
    assert_ne!(closure, Recipients::owner(None));
    assert_eq!(Recipients::from_stored(&json!("nonsense")), Recipients::users([]));
    assert_eq!(
        Recipients::from(ModelRef::new("User", 5)),
        Recipients::users([ModelRef::new("User", 5)])
    );
    let _ = Value::Null;
    let _ = NotificationsServiceProvider::new();
}

#[laravel::test(app = common::create)]
async fn closure_recipients_resolve_at_send_time_and_never_store(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let task = common::task("T", Some(&ann), None).await?;
    let target = r(&ann);
    let to = Recipients::resolve_with(move |subject| {
        let target = target.clone();
        Box::pin(async move {
            assert!(subject.is_some());
            Ok(vec![target])
        })
    });
    let result = notifications()
        .await?
        .send(SendNotification::new("tasks.due", to).about(r(&task)))
        .await?;
    assert_eq!(result.recipients(), vec![r(&ann)]);
    let closure = Recipients::resolve_with(|_| Box::pin(async { Ok(Vec::new()) }));
    let error = notifications()
        .await?
        .send(
            SendNotification::new("tasks.ping", r(&ann))
                .about(r(&task))
                .escalate("P1D", closure, None),
        )
        .await;
    assert!(error.is_err());
    Ok(())
}

#[laravel::model::model(table = "users", morph = "User")]
struct Formal {
    id: notifications_for_rust_laravel::HostKey,
    name: Option<String>,
}

impl notifications_for_rust_laravel::SoftDeletable for Formal {}

#[notifications_for_rust_laravel::async_trait]
impl notifications_for_rust_laravel::host::NotificationModel for Formal {
    fn notification_name(&self) -> Option<String> {
        Some("Dr. Ann Smith".to_owned())
    }
}

#[laravel::test(app = common::create)]
async fn the_greeting_uses_the_models_notification_name(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    let formal = Formal::query().find(ann.id).await?.expect("the user as Formal");
    assert_eq!(formal.name.as_deref(), Some("Ann"));
    let formal = notifications_for_rust_laravel::host::host(formal);
    let greeting = notifications_for_rust_laravel::mail::greeting(&formal);
    assert!(greeting.contains("Dr. Ann Smith"), "{greeting}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn cursor_pages_walk_the_inbox_newest_first(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let ann = common::user("Ann").await?;
    for _ in 0..3 {
        InboxItem::factory().for_recipient(&r(&ann)).create().await?;
    }
    let inbox = ann.inbox();
    let first = inbox.cursor_paginate(Some(2), None).await?;
    assert_eq!((first.items.len(), first.per_page), (2, 2));
    assert!(first.previous_cursor.is_none());
    let next = first.next_cursor.clone().expect("a next page");
    let second = inbox.cursor_paginate(Some(2), Some(&next)).await?;
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none() && second.previous_cursor.is_some());
    assert!(first.items[1].id > second.items[0].id, "older items on the later page");
    let json = serde_json::to_value(&second)?;
    assert!(
        json.get("data").is_some() && json.get("prev_cursor").is_some(),
        "{json}"
    );
    Ok(())
}

#[test]
fn a_stored_spec_whose_resolver_is_gone_stays_storable() {
    let stored = json!({"kind": "using", "resolver": "gone", "args": {"a": 1}});
    let spec = Recipients::from_stored(&stored);
    assert_eq!(spec.to_stored().ok(), Some(stored));
    assert_eq!(spec, Recipients::from_stored(&spec.to_stored().unwrap_or_default()));
}
