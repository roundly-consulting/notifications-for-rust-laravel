# Changelog

All notable changes to `notifications-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## Unreleased

### Added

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
