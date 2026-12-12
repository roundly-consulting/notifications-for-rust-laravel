//! Boot checks: bad config and bad types stop the boot, naming the problem; config reads outside
//! an application never panic.

mod common;

use notifications_for_rust_laravel::reminders::Reminder;
use notifications_for_rust_laravel::{Channel, NotificationsConfig, NotificationsServiceProvider, TypeBuilder};

async fn boot_error(provider: NotificationsServiceProvider, envs: &[(&str, &str)]) -> String {
    common::configure_with(provider, envs)
        .create()
        .boot()
        .await
        .err()
        .map_or_else(String::new, |error| error.to_string())
}

#[laravel::test]
async fn the_defaults_boot() {
    common::create().boot().await.unwrap_or_else(|error| panic!("{error}"));
}

#[laravel::test]
async fn an_invalid_setting_stops_the_boot() {
    for (key, value) in [
        ("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", "explode"),
        ("NOTIFICATIONS_KEY_TYPE", "uiid"),
        ("NOTIFICATIONS_QUIET_HOURS_DEFAULT", "late"),
        ("NOTIFICATIONS_DIGEST_TIME", "8am"),
        ("NOTIFICATIONS_DIGEST_WEEKLY_DAY", "someday"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_WHEN_LIMITED", "explode"),
        ("NOTIFICATIONS_MAIL_RATE_LIMIT_PER_RECIPIENT_MAX", "many"),
        ("NOTIFICATIONS_LIST_UNSUBSCRIBE_TTL", "soon"),
    ] {
        let error = boot_error(common::provider(), &[(key, value)]).await;
        assert!(!error.is_empty(), "{key}={value} booted");
    }
    let error = boot_error(
        common::provider(),
        &[("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED", "explode")],
    )
    .await;
    assert!(error.contains("NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED"), "{error}");
}

#[laravel::test]
async fn a_bad_type_stops_the_boot() {
    let duplicate = boot_error(common::provider().kind(common::task_due().make()), &[]).await;
    assert!(duplicate.contains("tasks.due"), "{duplicate}");

    let long = TypeBuilder::new("too.long")
        .channels([Channel::Inbox])
        .window(Some("P2D"))
        .title(|_| "x".to_owned());
    assert_ne!(boot_error(common::provider().kind(long.make()), &[]).await, "");

    let one_off = TypeBuilder::new("bad.rule")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|_| "x".to_owned())
        .reminders([Reminder::before("due_at", ["P1D"]).times(2)]);
    assert_ne!(boot_error(common::provider().kind(one_off.make()), &[]).await, "");

    let escalation = TypeBuilder::new("bad.escalation")
        .channels([Channel::Inbox])
        .subject_morph("Task", false)
        .access(|_, _| true)
        .title(|_| "x".to_owned())
        .reminders([Reminder::after("due_at", ["P1D"]).escalate(
            "P1D",
            notifications_for_rust_laravel::Recipients::owner(None),
            Some("golden.task_assigned"),
        )]);
    assert_ne!(boot_error(common::provider().kind(escalation.make()), &[]).await, "");
}

#[test]
fn the_config_reads_its_defaults_outside_an_application() {
    let config = NotificationsConfig::current();
    assert_eq!(config.routes_prefix, "notifications");
    // The defaults name bigint keys: a string-key build needs its key types set.
    let bigint = [
        notifications_for_rust_laravel::host_key_type(),
        notifications_for_rust_laravel::subject_key_type(),
        notifications_for_rust_laravel::context_key_type(),
        notifications_for_rust_laravel::primary_key_type(),
    ]
    .iter()
    .all(|built| *built == "bigint");
    assert_eq!(config.validate().is_ok(), bigint);
}
