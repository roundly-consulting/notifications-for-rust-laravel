<!-- roundly-hero:start -->
<p align="center">
  <a href="https://roundly-consulting.com/open-source/docs/notifications-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=notifications-for-rust-laravel">
    <img src="https://raw.githubusercontent.com/roundly-consulting/notifications-for-rust-laravel/main/art/hero.png" alt="Notifications for Rust Laravel — Roundly open source" width="100%">
  </a>
</p>
<!-- roundly-hero:end -->

<!-- roundly-badges:start -->
<p align="center">
  <a href="https://crates.io/crates/notifications-for-rust-laravel"><img src="https://img.shields.io/crates/v/notifications-for-rust-laravel?style=flat-square&label=release" alt="Latest release"></a>
  <a href="https://docs.rs/notifications-for-rust-laravel"><img src="https://img.shields.io/docsrs/notifications-for-rust-laravel?style=flat-square&label=docs.rs" alt="docs.rs"></a>
  <a href="https://github.com/roundly-consulting/notifications-for-rust-laravel/actions/workflows/run-tests.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/notifications-for-rust-laravel/run-tests.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/roundly-consulting/notifications-for-rust-laravel/actions/workflows/lint.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/notifications-for-rust-laravel/lint.yml?branch=main&style=flat-square&label=lint" alt="Lint"></a>
  <a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/donate-support%20our%20open%20source-F24E29?style=flat-square&logo=stripe&logoColor=white" alt="Donate"></a>
  <a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/patreon-become%20a%20patron-F96854?style=flat-square&logo=patreon&logoColor=white" alt="Patreon"></a>
  <a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=notifications-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=flat-square&logo=bitcoin&logoColor=white" alt="Crypto"></a>
</p>
<!-- roundly-badges:end -->

# Notifications for Rust Laravel

Typed notifications for Laravel Rust: a per-user inbox, mail that collapses bursts into one message,
quiet hours, daily and weekly digests, reminders with escalation, and per-user channel preferences.
It shares its tables and wire formats with the PHP package `notifications-for-laravel`.

## Installation

Requires Rust 1.99 and Laravel Rust 0.4.

```bash
cargo add notifications-for-rust-laravel
cargo add options-for-rust-laravel   # its provider stores the preferences
```

The crate's `sqlite`, `postgres` and `mysql` features are for its standalone builds, tests and
docs.rs only: your app's own `laravel-rust` driver feature (`database-postgres`, `database-mysql` or
`database-sqlite`) completes the build.

## Usage

Define your notification types and register the provider with the models that receive them
(preferences are stored through `options-for-rust-laravel`):

```rust
use laravel::model::model;
use notifications_for_rust_laravel::{
    Channel, NotificationModel, NotificationsServiceProvider, ReceivesNotifications, SoftDeletable, TypeBuilder,
};
use options_for_rust_laravel::OptionsServiceProvider;

#[model(table = "users", morph = "User")]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub email: Option<String>,
}

// The defaults read `name` and `email`; `ReceivesNotifications` adds `inbox()` and `preferences()`.
impl NotificationModel for User {}
impl ReceivesNotifications for User {}
impl SoftDeletable for User {} // or `const DELETED_AT` for a soft-deleted model

let task_assigned = TypeBuilder::new("tasks.assigned")
    .category("tasks")
    .channels([Channel::Inbox, Channel::Mail])
    .title(|payload| format!("Task {} assigned", payload.data_str("task").unwrap_or_default()))
    .url(|payload| payload.data_str("task").map(|task| format!("https://app.test/tasks/{task}")));

Application::configure().with_providers(|providers| {
    providers.add(OptionsServiceProvider::new());
    providers.add(NotificationsServiceProvider::new().model::<User>().kind(task_assigned.make()));
});
```

Send one, then read the recipient's inbox:

```rust
use notifications_for_rust_laravel::{ReceivesNotifications, SendNotification, notifications};
use notifications_for_rust_laravel::ModelRef;

notifications().await?
    .send(SendNotification::new("tasks.assigned", ModelRef::of(&ann)).by(ModelRef::of(&bob)).with("task", "T-1"))
    .await?;

let inbox = ann.inbox();
assert_eq!(inbox.unread_count().await?, 1);
let item = inbox.first().await?.expect("the notification");
assert_eq!(item.title, "Task T-1 assigned");
inbox.mark_read(item.id).await?;
```

<!-- roundly-docs:start -->
## Documentation

The full documentation (configuration, every feature and its API, and testing) lives on our
website: **[roundly-consulting.com/open-source/docs/notifications-for-rust-laravel](https://roundly-consulting.com/open-source/docs/notifications-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=notifications-for-rust-laravel)**

Release notes are in [CHANGELOG.md](CHANGELOG.md). To contribute, see the
[contributing guide](https://github.com/roundly-consulting/.github/blob/main/CONTRIBUTING.md).
<!-- roundly-docs:end -->

<!-- roundly-support:start -->
## Support our work

This crate is free and open source, built and maintained by
[Roundly Consulting](https://roundly-consulting.com/open-source?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=notifications-for-rust-laravel).
If it saves you time, please consider supporting our open-source work — a one-time donation, a
monthly pledge on Patreon or a crypto donation helps fund maintenance, new features and new
packages.

<a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/Donate-Support%20Roundly%20open%20source-F24E29?style=for-the-badge&logo=stripe&logoColor=white" alt="Donate to Roundly open source"></a>
<a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/Patreon-Become%20a%20patron-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Become a patron on Patreon"></a>
<a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=notifications-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/Crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=for-the-badge&logo=bitcoin&logoColor=white" alt="Donate crypto: BTC, ETH, BNB or SOL"></a>
<!-- roundly-support:end -->

## License

The MIT License (MIT). See [LICENSE.md](LICENSE.md).
