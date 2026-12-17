# Changelog

All notable changes to `notifications-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## 0.2.0 - 2026-12-17

### Changed

- Builds on Laravel Rust 0.4 (`laravel-rust = "0.4"`), with `package-toolkit-for-rust-laravel`,
  `options-for-rust-laravel` and `crypto-for-rust-laravel` 0.2.
- **Breaking:** with a ULID feature (`ulid-keys`, `ulid-subject-keys`, `ulid-context-keys`,
  `ulid-ids`), `HostKey`, `SubjectKey`, `ContextKey` and `NotificationId` are `laravel::str::Ulid`
  instead of the toolkit's removed `LowerUlid`, and `HostModelKey` is implemented for it. Keys still
  bind and store lower case; upper- and mixed-case spellings are still refused (a 404 on the HTTP
  routes), although `Ulid` itself now parses mixed case.

### Fixed

- An unkeyed fan-out's generated idempotency key is `fanout:<ULID>` in upper case again, as PHP's
  `'fanout:'.Str::ulid()` writes it (Laravel Rust 0.4's `Ulid` prints lower case).

## 0.1.0 - 2026-12-16

### Added

- UUID and ULID keys, the PHP twin's four key-type settings as features: `uuid-keys` / `ulid-keys`
  (users; forwarded to `options-for-rust-laravel`), `{bigint,uuid,ulid}-subject-keys`,
  `{bigint,uuid,ulid}-context-keys` and `uuid-ids` / `ulid-ids` (the package tables). Each
  `NOTIFICATIONS_*KEY_TYPE` must name the built type; a host model keyed unlike its setting fails
  the send with `InvalidConfiguration`. `HostKey`, `SubjectKey`, `ContextKey`, `NotificationId` and
  `HostModelKey` are public.
- `NotificationsServiceProvider::policy::<User, Task, _, _>(TaskPolicy::view)`: the default access
  check asks a subject's `#[policy]` ability (PHP's `notifications.access.ability`); the doctor warns
  about a subject without one.
- `ModelRef`, `RefKey`, `RenderReference` and `async_trait` re-exported at the crate root.
- `notifications:install` prints the setup steps (the PHP command also publishes).
- The Laravel Rust twin of `notifications-for-laravel` 1.4.0, on the same tables and wire formats:
  typed notification types, a per-user inbox with collapsing windows and contexts, leading and
  trailing mail with folding, quiet hours, daily and weekly digests, reminders before, after or at
  an instant, repeating reminders (`Reminder::every`), escalation, snoozing and acknowledging,
  per-user channel, category, digest, quiet-hours and timezone preferences, one-click
  unsubscribe, an optional mail rate limit, the `inbox` notification channel, a JSON API and the
  `notifications:sweep`, `notifications:prune`, `notifications:types`, `notifications:doctor`
  and `notifications:reminders:sync` commands.
- `NotificationsFake`, recording every write with `assert_*` helpers.
- English and Slovak translations.
- `InboxHandle::cursor_paginate(per_page, cursor)` returning `InboxCursorPage` (PHP `cursorPaginate`).
- `NotificationsError::UnknownResolver` for `Recipients::using` with an unregistered name.

### Changed

- Zone names from PHP's `ALL_WITH_BC` list resolve through the toolkit's `timezone::get_with_bc`:
  a link the host's tz database lacks (`US/Eastern` on Ubuntu without `tzdata-legacy`) comes from the
  IANA copy bundled into the binary instead of computing as UTC.
- `preferences::valid_timezone` checks PHP's `listIdentifiers(ALL_WITH_BC)` (the toolkit's copy),
  spelled exactly, as the PHP twin does: `europe/london` and names only the host's tz database
  holds are refused, and links such as `US/Eastern` pass on hosts without the legacy zone files.
- Builds on Laravel Rust 0.3 (`laravel-rust = "0.3"`); migrations take 0.3's `Transaction`.
- ULID keys (`ulid-keys`, `ulid-subject-keys`, `ulid-context-keys`, `ulid-ids`) are the toolkit's
  `LowerUlid`: bound, stored and read lower case, as PHP's `HasUlids` writes them, so rows the PHP twin
  wrote match on PostgreSQL and SQLite. `HostModelKey` is implemented for `LowerUlid` instead of
  `Ulid` and no longer requires `Default`; an upper-case ULID is refused (breaking).
- `NotificationModel` requires `SoftDeletable` (re-exported from the toolkit; breaking): a model's
  `DELETED_AT` column decides when it is trashed, instead of a serialized `deleted_at` attribute. As
  PHP's `SoftDeletes` scope does, a trashed recipient is gone for a mail delivery, a digest and an
  unsubscribe link, a trashed actor renders as none, and a trashed recipient leaves a reminder chain's
  known recipients (`HostModels::load_live`).
- Event listeners run after the surrounding transaction commits and never after a rollback, like
  PHP's `ShouldDispatchAfterCommit` (they ran at dispatch).
- A queued job renders in `APP_LOCALE`, like a PHP worker, not in the dispatcher's locale.
- Developer errors that named PHP concepts (`InvalidRecipient`, `UnresolvableRecipients`,
  `MissingAccessCheck`, the subject problem of `InvalidType`) name the Rust API.

### Fixed

- `notifications()` and the container lookups return an error outside an application instead of
  panicking; a negative key spelled as a string (`"-5"`) is refused like `"05"`.
- Trashing a subject (an update that sets `deleted_at`) forgets its items and reminders, and the
  cleanup runs inside the host's transaction, so a failure rolls the delete back.
- `counts()` groups in the database instead of loading the inbox.
- Delivery transactions retry deadlocks (three attempts).
- Mail, digest and reminder failures are reported; a failing digest render or address lookup
  retries instead of leaving the run `sending`.
- The digest sweep, the reminder backfill and recipient loading no longer read whole tables or one
  row per query.
- The preferences lock is held until the host's transaction commits and is re-entrant inside it.
- The greeting uses `NotificationModel::notification_name()`.
- Huge configured windows no longer overflow.
- A send about a trashed subject the type does not allow resolves its recipients from the loaded
  subject (like PHP) and skips them as `no_access`, instead of failing with `NoOwnerSubject`.
- The fake records the normalised recipient list (the actor dropped unless the type notifies it,
  duplicates and missing models gone), like PHP.
- The fake's `subject_deleted` cancels the reminders through the fake (so `with_reminders(true)`
  runs it) and records `SubjectDeleted` only when the mode is not `keep`.
- The reminder backfill (`notifications:reminders:sync`) skips soft-deleted subjects and does not
  count them.
- The inbox item resource renders a soft-deleted subject or actor as `null` and passes `None` to
  the title, body and url callbacks, like PHP's morph relations.
