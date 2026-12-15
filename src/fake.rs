//! A test double for the package's API (PHP `NotificationsFake`): records every operation,
//! runs nothing unless told to, and asserts what was recorded.

use std::sync::{Arc, Mutex, PoisonError};

use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

use crate::contract::NotificationsApi;
use crate::data::{InboxMessage, PruneReport, SendNotification, SendResult, SweepReport};
use crate::enums::{CancelReason, Channel, DigestFrequency, NotificationOperation, ReminderKind, UnsubscribeOutcome};
use crate::error::Result;
use crate::host::HostModels;
use crate::inbox::InboxFilter;
use crate::mail::UnsubscribeResult;
use crate::manager::NotificationsManager;
use crate::models::{InboxItem, NotificationReminder};
use crate::preferences::{DigestPreferenceData, PreferencesUpdate};
use crate::recipients::Recipients;
use crate::reminders::ReminderRule;
use crate::time::QuietHours;
use crate::types::TypeRegistry;

const REMINDER_OPERATIONS: [NotificationOperation; 8] = [
    NotificationOperation::SyncReminders,
    NotificationOperation::ScheduleReminders,
    NotificationOperation::Remind,
    NotificationOperation::CancelReminders,
    NotificationOperation::SnoozeReminders,
    NotificationOperation::Acknowledge,
    NotificationOperation::FireReminders,
    NotificationOperation::BackfillReminders,
];

/// One recorded operation and the values it was called with.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RecordedOperation {
    /// What ran.
    pub operation: NotificationOperation,
    /// The type key.
    pub kind: Option<String>,
    /// The category.
    pub category: Option<String>,
    /// The subject.
    pub subject: Option<ModelRef>,
    /// The recipient (inbox operations, unsubscribes, reminder filters).
    pub recipient: Option<ModelRef>,
    /// The user (preference operations).
    pub user: Option<ModelRef>,
    /// The resolved recipients (sends).
    pub recipients: Vec<ModelRef>,
    /// The channels (preference operations).
    pub channels: Vec<Channel>,
    /// The switch (`None`: back to the default).
    pub enabled: Option<bool>,
    /// The send.
    pub send: Option<SendNotification>,
    /// The digest set.
    pub digest: Option<DigestPreferenceData>,
    /// The quiet hours set.
    pub quiet_hours: Option<QuietHours>,
    /// The timezone set.
    pub timezone: Option<String>,
    /// The update applied.
    pub update: Option<PreferencesUpdate>,
    /// Whether finished chains restart.
    pub restart: Option<bool>,
    /// The snooze end.
    pub until: Option<Timestamp>,
    /// The inbox item.
    pub item: Option<crate::NotificationId>,
}

impl RecordedOperation {
    fn new(operation: NotificationOperation) -> Self {
        Self {
            operation,
            kind: None,
            category: None,
            subject: None,
            recipient: None,
            user: None,
            recipients: Vec::new(),
            channels: Vec::new(),
            enabled: None,
            send: None,
            digest: None,
            quiet_hours: None,
            timezone: None,
            update: None,
            restart: None,
            until: None,
            item: None,
        }
    }
}

/// Whether two references name the same model (`"5"` and `5` do, `"05"` doesn't).
fn same(a: &ModelRef, b: &ModelRef) -> bool {
    a.kind == b.kind
        && match (a.id.as_int(), b.id.as_int()) {
            (Some(a), Some(b)) => a == b,
            _ => a.id == b.id,
        }
}

fn concerns(value: Option<&ModelRef>, model: Option<&ModelRef>) -> bool {
    match model {
        None => true,
        Some(model) => value.is_some_and(|value| same(value, model)),
    }
}

/// Records every operation instead of running it. Swap it in for the API:
///
/// ```ignore
/// let fake = NotificationsFake::new();
/// app.instance_as(fake.clone() as Arc<dyn NotificationsApi>);
/// // … run the code under test …
/// fake.assert_sent("tasks.assigned", Some(&user), None, None);
/// ```
#[derive(Debug, Default)]
pub struct NotificationsFake {
    recorded: Mutex<Vec<RecordedOperation>>,
    passthrough: Mutex<bool>,
    reminders: Mutex<bool>,
}

impl NotificationsFake {
    /// A fake that runs nothing.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Records and also runs every operation for real.
    pub fn passthrough(&self, on: bool) -> &Self {
        *self.passthrough.lock().unwrap_or_else(PoisonError::into_inner) = on;
        self
    }

    /// Records and also runs the reminder operations, so a test sees what a reminder sends.
    pub fn with_reminders(&self, on: bool) -> &Self {
        *self.reminders.lock().unwrap_or_else(PoisonError::into_inner) = on;
        self
    }

    /// Every recorded operation (of one kind).
    #[must_use]
    pub fn recorded(&self, operation: Option<NotificationOperation>) -> Vec<RecordedOperation> {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|recorded| operation.is_none_or(|operation| recorded.operation == operation))
            .cloned()
            .collect()
    }

    fn runs(&self, operation: NotificationOperation) -> bool {
        *self.passthrough.lock().unwrap_or_else(PoisonError::into_inner)
            || (*self.reminders.lock().unwrap_or_else(PoisonError::into_inner)
                && REMINDER_OPERATIONS.contains(&operation))
    }

    fn push(&self, recorded: RecordedOperation) {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(recorded);
    }

    async fn key_of(kind: &str) -> String {
        TypeRegistry::current()
            .await
            .get(kind)
            .map_or_else(|| kind.to_owned(), |kind| kind.key().to_owned())
    }

    fn matching(
        &self,
        operation: NotificationOperation,
        filter: impl Fn(&RecordedOperation) -> bool,
    ) -> Vec<RecordedOperation> {
        self.recorded(Some(operation))
            .into_iter()
            .filter(|recorded| filter(recorded))
            .collect()
    }

    fn sends(&self, kind: &str, to: Option<&ModelRef>, about: Option<&ModelRef>) -> Vec<RecordedOperation> {
        self.matching(NotificationOperation::Send, |send| {
            send.kind.as_deref() == Some(kind)
                && concerns(send.subject.as_ref(), about)
                && to.is_none_or(|to| send.recipients.iter().any(|recipient| same(recipient, to)))
        })
    }

    fn reminder_sends(
        &self,
        kind: &str,
        to: Option<&ModelRef>,
        about: Option<&ModelRef>,
        escalations: bool,
    ) -> Vec<RecordedOperation> {
        self.sends(kind, to, about)
            .into_iter()
            .filter(|send| {
                send.send
                    .as_ref()
                    .is_some_and(|data| data.is_reminder() && (data.escalation_level() > 0) == escalations)
            })
            .collect()
    }

    // Sends ---------------------------------------------------------------------------------

    /// Asserts `kind` was sent (to `to`, about `about`, exactly `times` times).
    ///
    /// # Panics
    ///
    /// When no send matches, or the count differs.
    #[track_caller]
    pub fn assert_sent(&self, kind: &str, to: Option<&ModelRef>, about: Option<&ModelRef>, times: Option<usize>) {
        let matching = self.sends(kind, to, about).len();
        match times {
            Some(times) => assert_eq!(
                matching, times,
                "Expected [{kind}] to be sent {times} time(s), but it was sent {matching} time(s)."
            ),
            None => assert!(matching > 0, "Expected [{kind}] to be sent, but no send matched."),
        }
    }

    /// Asserts `kind` was not sent (to `to`, about `about`).
    ///
    /// # Panics
    ///
    /// When a send matches.
    #[track_caller]
    pub fn assert_not_sent(&self, kind: &str, to: Option<&ModelRef>, about: Option<&ModelRef>) {
        let matching = self.sends(kind, to, about).len();
        assert_eq!(
            matching, 0,
            "Expected [{kind}] not to be sent, but it was sent {matching} time(s)."
        );
    }

    /// Asserts nothing was sent.
    ///
    /// # Panics
    ///
    /// When anything was.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        let sent = self.recorded(Some(NotificationOperation::Send)).len();
        assert_eq!(
            sent, 0,
            "Expected nothing to be sent, but {sent} send(s) were recorded."
        );
    }

    // Inbox ---------------------------------------------------------------------------------

    #[track_caller]
    fn assert_for(&self, operation: NotificationOperation, recipient: Option<&ModelRef>, message: &str) {
        assert!(
            !self
                .matching(operation, |op| concerns(op.recipient.as_ref(), recipient))
                .is_empty(),
            "{message}"
        );
    }

    /// Asserts an item was marked read (or all were), for `recipient`.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_marked_read(&self, recipient: Option<&ModelRef>) {
        let any = !self
            .matching(NotificationOperation::MarkRead, |op| {
                concerns(op.recipient.as_ref(), recipient)
            })
            .is_empty()
            || !self
                .matching(NotificationOperation::MarkAllRead, |op| {
                    concerns(op.recipient.as_ref(), recipient)
                })
                .is_empty();
        assert!(any, "Expected an inbox item to be marked read, but none was.");
    }

    /// Asserts an item was marked unread.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_marked_unread(&self, recipient: Option<&ModelRef>) {
        self.assert_for(
            NotificationOperation::MarkUnread,
            recipient,
            "Expected an inbox item to be marked unread, but none was.",
        );
    }

    /// Asserts an item was archived.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_archived(&self, recipient: Option<&ModelRef>) {
        self.assert_for(
            NotificationOperation::Archive,
            recipient,
            "Expected an inbox item to be archived, but none was.",
        );
    }

    /// Asserts an item was unarchived.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_unarchived(&self, recipient: Option<&ModelRef>) {
        self.assert_for(
            NotificationOperation::Unarchive,
            recipient,
            "Expected an inbox item to be unarchived, but none was.",
        );
    }

    /// Asserts an item was deleted.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_deleted(&self, recipient: Option<&ModelRef>) {
        self.assert_for(
            NotificationOperation::Delete,
            recipient,
            "Expected an inbox item to be deleted, but none was.",
        );
    }

    /// Asserts nothing was marked read.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_marked_read(&self) {
        let count = self.recorded(Some(NotificationOperation::MarkRead)).len()
            + self.recorded(Some(NotificationOperation::MarkAllRead)).len();
        assert_eq!(
            count, 0,
            "Expected nothing to be marked read, but {count} operation(s) were recorded."
        );
    }

    /// Asserts nothing was archived.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_archived(&self) {
        let count = self.recorded(Some(NotificationOperation::Archive)).len();
        assert_eq!(
            count, 0,
            "Expected nothing to be archived, but {count} operation(s) were recorded."
        );
    }

    /// Asserts an inbox message (of `kind`) was written to `recipient`.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_inbox_message(&self, recipient: &ModelRef, kind: Option<&str>) {
        let matching = self.matching(NotificationOperation::InboxMessage, |op| {
            concerns(op.recipient.as_ref(), Some(recipient)) && kind.is_none_or(|kind| op.kind.as_deref() == Some(kind))
        });
        assert!(
            !matching.is_empty(),
            "Expected an inbox message to the recipient, but none was recorded."
        );
    }

    /// Asserts a deleted subject's notifications were forgotten.
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_subject_forgotten(&self, subject: &ModelRef) {
        let matching = self.matching(NotificationOperation::SubjectDeleted, |op| {
            concerns(op.subject.as_ref(), Some(subject))
        });
        assert!(
            !matching.is_empty(),
            "Expected the subject's notifications to be forgotten, but they were not."
        );
    }

    /// Asserts a subject's notifications were revoked (for `recipient`).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_revoked(&self, subject: &ModelRef, recipient: Option<&ModelRef>) {
        let matching = self.matching(NotificationOperation::Revoke, |op| {
            concerns(op.subject.as_ref(), Some(subject)) && concerns(op.recipient.as_ref(), recipient)
        });
        assert!(
            !matching.is_empty(),
            "Expected notifications of the subject to be revoked, but they were not."
        );
    }

    // Preferences ---------------------------------------------------------------------------

    fn preference(&self, user: &ModelRef, kind: &str, channel: Channel) -> Vec<RecordedOperation> {
        self.matching(NotificationOperation::SetPreference, |op| {
            concerns(op.user.as_ref(), Some(user)) && op.kind.as_deref() == Some(kind) && op.channels.contains(&channel)
        })
    }

    /// Asserts `channel` of `kind` was switched to `enabled` for `user`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_preference_set(&self, user: &ModelRef, kind: &str, channel: Channel, enabled: bool) {
        let matching = self
            .preference(user, kind, channel)
            .into_iter()
            .filter(|op| op.enabled == Some(enabled))
            .count();
        assert!(
            matching > 0,
            "Expected [{kind}] {} to be set to {enabled}, but it was not.",
            channel.as_str()
        );
    }

    /// Asserts `user` muted `kind`.
    ///
    /// # Panics
    ///
    /// When they didn't.
    #[track_caller]
    pub fn assert_muted(&self, user: &ModelRef, kind: &str) {
        let matching = self.matching(NotificationOperation::SetPreference, |op| {
            concerns(op.user.as_ref(), Some(user)) && op.kind.as_deref() == Some(kind) && op.enabled == Some(false)
        });
        assert!(!matching.is_empty(), "Expected [{kind}] to be muted, but it was not.");
    }

    /// Asserts `channel` of `category` was set to `enabled` (`None`: reset) for `user`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_category_preference_set(
        &self,
        user: &ModelRef,
        category: &str,
        channel: Channel,
        enabled: Option<bool>,
    ) {
        let matching = self.matching(NotificationOperation::SetCategoryPreference, |op| {
            concerns(op.user.as_ref(), Some(user))
                && op.category.as_deref() == Some(category)
                && op.channels.contains(&channel)
                && op.enabled == enabled
        });
        assert!(
            !matching.is_empty(),
            "Expected the [{category}] category {} preference to be set, but it was not.",
            channel.as_str()
        );
    }

    /// Asserts `user`'s preferences were reset.
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_preferences_reset(&self, user: &ModelRef) {
        let matching = self.matching(NotificationOperation::ResetPreferences, |op| {
            concerns(op.user.as_ref(), Some(user))
        });
        assert!(
            !matching.is_empty(),
            "Expected the preferences to be reset, but they were not."
        );
    }

    /// Asserts `user`'s digest was set.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_digest_set(&self, user: &ModelRef, frequency: DigestFrequency, time: Option<&str>) {
        let matching = self.matching(NotificationOperation::SetDigest, |op| {
            concerns(op.user.as_ref(), Some(user))
                && op.digest.as_ref().is_some_and(|digest| {
                    digest.frequency == frequency && (time.is_none() || digest.time.as_deref() == time)
                })
        });
        assert!(
            !matching.is_empty(),
            "Expected the digest to be set to [{}], but it was not.",
            frequency.as_str()
        );
    }

    /// Asserts `user`'s quiet hours were set (`None`: cleared).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_quiet_hours_set(&self, user: &ModelRef, window: Option<(&str, &str)>) {
        let matching = self.matching(NotificationOperation::SetQuietHours, |op| {
            concerns(op.user.as_ref(), Some(user))
                && match (window, &op.quiet_hours) {
                    (None, None) => true,
                    (Some((start, end)), Some(quiet)) => quiet.start == start && quiet.end == end,
                    _ => false,
                }
        });
        assert!(
            !matching.is_empty(),
            "Expected the quiet hours to be set, but they were not."
        );
    }

    /// Asserts `user`'s timezone was set (`None`: cleared).
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_timezone_set(&self, user: &ModelRef, timezone: Option<&str>) {
        let matching = self.matching(NotificationOperation::SetTimezone, |op| {
            concerns(op.user.as_ref(), Some(user)) && op.timezone.as_deref() == timezone
        });
        assert!(!matching.is_empty(), "Expected the timezone to be set, but it was not.");
    }

    /// Asserts `user`'s preferences were updated at once (and `filter` accepts the update).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_preferences_updated(&self, user: &ModelRef, filter: impl Fn(&PreferencesUpdate) -> bool) {
        let matching = self.matching(NotificationOperation::UpdatePreferences, |op| {
            concerns(op.user.as_ref(), Some(user)) && op.update.as_ref().is_some_and(&filter)
        });
        assert!(
            !matching.is_empty(),
            "Expected the preferences to be updated, but they were not."
        );
    }

    /// Asserts no preference changed.
    ///
    /// # Panics
    ///
    /// When one did.
    #[track_caller]
    pub fn assert_no_preference_changed(&self) {
        let operations = [
            NotificationOperation::SetPreference,
            NotificationOperation::SetCategoryPreference,
            NotificationOperation::ResetPreferences,
            NotificationOperation::SetDigest,
            NotificationOperation::SetQuietHours,
            NotificationOperation::SetTimezone,
            NotificationOperation::UpdatePreferences,
            NotificationOperation::Unsubscribe,
        ];
        let count = self
            .recorded(None)
            .iter()
            .filter(|op| operations.contains(&op.operation))
            .count();
        assert_eq!(count, 0, "Expected no preference change, but {count} were recorded.");
    }

    /// Asserts an unsubscribe link was redeemed (for `recipient`, of `kind`).
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_unsubscribed(&self, recipient: Option<&ModelRef>, kind: Option<&str>) {
        let matching = self.matching(NotificationOperation::Unsubscribe, |op| {
            concerns(op.recipient.as_ref(), recipient) && kind.is_none_or(|kind| op.kind.as_deref() == Some(kind))
        });
        assert!(!matching.is_empty(), "Expected an unsubscribe, but none was recorded.");
    }

    /// Asserts nothing was unsubscribed.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_unsubscribed(&self) {
        let count = self.recorded(Some(NotificationOperation::Unsubscribe)).len();
        assert_eq!(count, 0, "Expected no unsubscribe, but {count} were recorded.");
    }

    // Reminders -----------------------------------------------------------------------------

    /// Asserts a subject's reminders were synced.
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_reminders_synced(&self, subject: &ModelRef) {
        let matching = self.matching(NotificationOperation::SyncReminders, |op| {
            concerns(op.subject.as_ref(), Some(subject))
        });
        assert!(
            !matching.is_empty(),
            "Expected the subject's reminders to be synced, but they were not."
        );
    }

    /// Asserts `kind`'s reminders were scheduled for `subject` (with `restart`).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_reminder_scheduled(&self, subject: &ModelRef, kind: &str, restart: Option<bool>) {
        let matching = self.matching(NotificationOperation::ScheduleReminders, |op| {
            concerns(op.subject.as_ref(), Some(subject))
                && op.kind.as_deref() == Some(kind)
                && (restart.is_none() || op.restart == restart)
        });
        assert!(
            !matching.is_empty(),
            "Expected [{kind}] reminders to be scheduled, but they were not."
        );
    }

    /// Asserts no reminder was scheduled.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_reminders_scheduled(&self) {
        let count = self
            .recorded(None)
            .iter()
            .filter(|op| {
                matches!(
                    op.operation,
                    NotificationOperation::ScheduleReminders | NotificationOperation::Remind
                )
            })
            .count();
        assert_eq!(
            count, 0,
            "Expected no reminders to be scheduled, but {count} were recorded."
        );
    }

    /// Asserts a subject's reminders were cancelled (for `recipient`).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_reminders_cancelled(&self, subject: &ModelRef, recipient: Option<&ModelRef>) {
        let matching = self.matching(NotificationOperation::CancelReminders, |op| {
            concerns(op.subject.as_ref(), Some(subject)) && concerns(op.recipient.as_ref(), recipient)
        });
        assert!(
            !matching.is_empty(),
            "Expected the subject's reminders to be cancelled, but they were not."
        );
    }

    /// Asserts a subject's reminders were snoozed (for `recipient`, of `kind`, until `until`).
    ///
    /// # Panics
    ///
    /// When they weren't.
    #[track_caller]
    pub fn assert_reminders_snoozed(
        &self,
        subject: &ModelRef,
        recipient: Option<&ModelRef>,
        kind: Option<&str>,
        until: Option<Timestamp>,
    ) {
        let matching = self.matching(NotificationOperation::SnoozeReminders, |op| {
            concerns(op.subject.as_ref(), Some(subject))
                && concerns(op.recipient.as_ref(), recipient)
                && kind.is_none_or(|kind| op.kind.as_deref() == Some(kind))
                && until.is_none_or(|until| op.until == Some(until))
        });
        assert!(
            !matching.is_empty(),
            "Expected the subject's reminders to be snoozed, but they were not."
        );
    }

    /// Asserts a subject was acknowledged (for `kind`).
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_acknowledged(&self, subject: &ModelRef, kind: Option<&str>) {
        let matching = self.matching(NotificationOperation::Acknowledge, |op| {
            concerns(op.subject.as_ref(), Some(subject)) && kind.is_none_or(|kind| op.kind.as_deref() == Some(kind))
        });
        assert!(
            !matching.is_empty(),
            "Expected the subject to be acknowledged, but it was not."
        );
    }

    /// Asserts `recipient` was reminded of `kind` (exactly `times`, about `about`).
    ///
    /// # Panics
    ///
    /// When they weren't, or the count differs.
    #[track_caller]
    pub fn assert_reminded(&self, recipient: &ModelRef, kind: &str, times: Option<usize>, about: Option<&ModelRef>) {
        let matching = self.reminder_sends(kind, Some(recipient), about, false).len();
        match times {
            Some(times) => assert_eq!(
                matching, times,
                "Expected the recipient to be reminded of [{kind}] {times} time(s), but they were reminded {matching} time(s)."
            ),
            None => assert!(
                matching > 0,
                "Expected the recipient to be reminded of [{kind}], but they were not."
            ),
        }
    }

    /// Asserts `recipient` was not reminded of `kind`.
    ///
    /// # Panics
    ///
    /// When they were.
    #[track_caller]
    pub fn assert_not_reminded(&self, recipient: &ModelRef, kind: &str, about: Option<&ModelRef>) {
        let matching = self.reminder_sends(kind, Some(recipient), about, false).len();
        assert_eq!(
            matching, 0,
            "Expected the recipient not to be reminded of [{kind}], but they were reminded {matching} time(s)."
        );
    }

    /// Asserts `kind` escalated (to `to`, exactly `times`, about `about`).
    ///
    /// # Panics
    ///
    /// When it didn't, or the count differs.
    #[track_caller]
    pub fn assert_escalated(&self, kind: &str, to: Option<&ModelRef>, times: Option<usize>, about: Option<&ModelRef>) {
        let matching = self.reminder_sends(kind, to, about, true).len();
        match times {
            Some(times) => assert_eq!(
                matching, times,
                "Expected [{kind}] to escalate {times} time(s), but it escalated {matching} time(s)."
            ),
            None => assert!(matching > 0, "Expected [{kind}] to escalate, but it did not."),
        }
    }

    // Maintenance ---------------------------------------------------------------------------

    /// Asserts a sweep ran.
    ///
    /// # Panics
    ///
    /// When none did.
    #[track_caller]
    pub fn assert_swept(&self) {
        assert!(
            !self.recorded(Some(NotificationOperation::Sweep)).is_empty(),
            "Expected a sweep, but none ran."
        );
    }

    /// Asserts a prune ran.
    ///
    /// # Panics
    ///
    /// When none did.
    #[track_caller]
    pub fn assert_pruned(&self) {
        assert!(
            !self.recorded(Some(NotificationOperation::Prune)).is_empty(),
            "Expected a prune, but none ran."
        );
    }

    /// Asserts `operation` was recorded (where `filter` accepts it, exactly `times`).
    ///
    /// # Panics
    ///
    /// When it wasn't, or the count differs.
    #[track_caller]
    pub fn assert_recorded(
        &self,
        operation: NotificationOperation,
        filter: impl Fn(&RecordedOperation) -> bool,
        times: Option<usize>,
    ) {
        let matching = self.matching(operation, filter).len();
        match times {
            Some(times) => assert_eq!(
                matching,
                times,
                "Expected [{}] {times} time(s), but it was recorded {matching} time(s).",
                operation.as_str()
            ),
            None => assert!(
                matching > 0,
                "Expected [{}] to be recorded, but it was not.",
                operation.as_str()
            ),
        }
    }

    /// Asserts `operation` was not recorded (where `filter` accepts it).
    ///
    /// # Panics
    ///
    /// When it was.
    #[track_caller]
    pub fn assert_not_recorded(&self, operation: NotificationOperation, filter: impl Fn(&RecordedOperation) -> bool) {
        let matching = self.matching(operation, filter).len();
        assert_eq!(
            matching,
            0,
            "Expected [{}] not to be recorded, but it was recorded {matching} time(s).",
            operation.as_str()
        );
    }
}

fn real() -> NotificationsManager {
    NotificationsManager::new()
}

#[async_trait]
impl NotificationsApi for NotificationsFake {
    async fn send(&self, input: SendNotification) -> Result<SendResult> {
        // The real send's up-front checks: a send that would fail in production fails here too.
        let config = crate::config::NotificationsConfig::current();
        let types = TypeRegistry::current().await;
        let models = HostModels::current().await;
        let prepared = crate::sending::prepare(&input, &types, &models, &config).await?;
        // What PHP's fake records: the resolved list, normalised like the real send (the actor
        // dropped unless the type notifies it, duplicates and unknown or missing models gone).
        let recipients = match input
            .recipients
            .resolve(prepared.loaded_subject.as_ref(), &models)
            .await
        {
            Ok(references) => {
                crate::recipients::normalise(references, input.actor.as_ref(), prepared.kind.notify_actor(), &models)
                    .await
                    .map_or_default(|hosts| hosts.iter().map(|host| host.reference()).collect())
            }
            Err(_) => Vec::new(),
        };
        let kind = prepared.kind.key().to_owned();
        let mut recorded = RecordedOperation::new(NotificationOperation::Send);
        recorded.kind = Some(kind.clone());
        recorded.subject.clone_from(&input.subject);
        recorded.recipients = recipients;
        recorded.send = Some(input.clone());
        self.push(recorded);
        if self.runs(NotificationOperation::Send) {
            return real().send(input).await;
        }
        Ok(SendResult {
            kind,
            outcomes: Vec::new(),
            queued: 0,
        })
    }

    async fn inbox_message(&self, recipient: &ModelRef, message: InboxMessage) -> Result<Option<InboxItem>> {
        let mut recorded = RecordedOperation::new(NotificationOperation::InboxMessage);
        recorded.recipient = Some(recipient.clone());
        recorded.kind = Some(Self::key_of(&message.kind).await);
        recorded.subject.clone_from(&message.subject);
        self.push(recorded);
        if self.runs(NotificationOperation::InboxMessage) {
            return real().inbox_message(recipient, message).await;
        }
        Ok(None)
    }

    async fn mark_read(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        self.inbox_op(NotificationOperation::MarkRead, recipient, Some(item));
        if self.runs(NotificationOperation::MarkRead) {
            return real().mark_read(recipient, item).await;
        }
        Ok(())
    }

    async fn mark_unread(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        self.inbox_op(NotificationOperation::MarkUnread, recipient, Some(item));
        if self.runs(NotificationOperation::MarkUnread) {
            return real().mark_unread(recipient, item).await;
        }
        Ok(())
    }

    async fn mark_all_read(&self, recipient: &ModelRef, filter: &InboxFilter) -> Result<u64> {
        self.inbox_op(NotificationOperation::MarkAllRead, recipient, None);
        if self.runs(NotificationOperation::MarkAllRead) {
            return real().mark_all_read(recipient, filter).await;
        }
        Ok(0)
    }

    async fn archive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        self.inbox_op(NotificationOperation::Archive, recipient, Some(item));
        if self.runs(NotificationOperation::Archive) {
            return real().archive(recipient, item).await;
        }
        Ok(())
    }

    async fn unarchive(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        self.inbox_op(NotificationOperation::Unarchive, recipient, Some(item));
        if self.runs(NotificationOperation::Unarchive) {
            return real().unarchive(recipient, item).await;
        }
        Ok(())
    }

    async fn delete(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        self.inbox_op(NotificationOperation::Delete, recipient, Some(item));
        if self.runs(NotificationOperation::Delete) {
            return real().delete(recipient, item).await;
        }
        Ok(())
    }

    async fn revoke(&self, subject: &ModelRef, recipient: Option<&ModelRef>) -> Result<u64> {
        let mut recorded = RecordedOperation::new(NotificationOperation::Revoke);
        recorded.subject = Some(subject.clone());
        recorded.recipient = recipient.cloned();
        self.push(recorded);
        if self.runs(NotificationOperation::Revoke) {
            return real().revoke(subject, recipient).await;
        }
        Ok(0)
    }

    async fn subject_deleted(&self, subject: &ModelRef) -> Result<u64> {
        // The manager's steps, each through the fake (PHP `SubjectLifecycle::deleted`): the
        // reminders are cancelled, and the inbox is forgotten only when the mode isn't `keep`.
        self.cancel_reminders(subject, None, CancelReason::SubjectDeleted, None)
            .await?;
        let mode = crate::config::NotificationsConfig::current().on_subject_deleted;
        if mode == "keep" {
            return Ok(0);
        }
        let mut recorded = RecordedOperation::new(NotificationOperation::SubjectDeleted);
        recorded.subject = Some(subject.clone());
        self.push(recorded);
        if self.runs(NotificationOperation::SubjectDeleted) {
            return crate::actions::ForgetSubjectInbox::new().execute(subject, &mode).await;
        }
        Ok(0)
    }

    async fn set_preference(
        &self,
        user: &ModelRef,
        kind: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        let mut recorded = RecordedOperation::new(NotificationOperation::SetPreference);
        recorded.user = Some(user.clone());
        recorded.kind = Some(Self::key_of(kind).await);
        recorded.channels = channels.to_vec();
        recorded.enabled = enabled;
        self.push(recorded);
        if self.runs(NotificationOperation::SetPreference) {
            return real().set_preference(user, kind, channels, enabled).await;
        }
        Ok(())
    }

    async fn set_category_preference(
        &self,
        user: &ModelRef,
        category: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        let mut recorded = RecordedOperation::new(NotificationOperation::SetCategoryPreference);
        recorded.user = Some(user.clone());
        recorded.category = Some(category.to_owned());
        recorded.channels = channels.to_vec();
        recorded.enabled = enabled;
        self.push(recorded);
        if self.runs(NotificationOperation::SetCategoryPreference) {
            return real().set_category_preference(user, category, channels, enabled).await;
        }
        Ok(())
    }

    async fn reset_preferences(&self, user: &ModelRef) -> Result<()> {
        self.user_op(NotificationOperation::ResetPreferences, user, |_| {});
        if self.runs(NotificationOperation::ResetPreferences) {
            return real().reset_preferences(user).await;
        }
        Ok(())
    }

    async fn set_digest(&self, user: &ModelRef, preference: &DigestPreferenceData) -> Result<()> {
        self.user_op(NotificationOperation::SetDigest, user, |recorded| {
            recorded.digest = Some(preference.clone());
        });
        if self.runs(NotificationOperation::SetDigest) {
            return real().set_digest(user, preference).await;
        }
        Ok(())
    }

    async fn set_quiet_hours(&self, user: &ModelRef, quiet: Option<&QuietHours>) -> Result<()> {
        self.user_op(NotificationOperation::SetQuietHours, user, |recorded| {
            recorded.quiet_hours = quiet.cloned();
        });
        if self.runs(NotificationOperation::SetQuietHours) {
            return real().set_quiet_hours(user, quiet).await;
        }
        Ok(())
    }

    async fn set_timezone(&self, user: &ModelRef, timezone: Option<&str>) -> Result<()> {
        self.user_op(NotificationOperation::SetTimezone, user, |recorded| {
            recorded.timezone = timezone.map(str::to_owned);
        });
        if self.runs(NotificationOperation::SetTimezone) {
            return real().set_timezone(user, timezone).await;
        }
        Ok(())
    }

    async fn update_preferences(&self, user: &ModelRef, update: &PreferencesUpdate) -> Result<()> {
        self.user_op(NotificationOperation::UpdatePreferences, user, |recorded| {
            recorded.update = Some(update.clone());
        });
        if self.runs(NotificationOperation::UpdatePreferences) {
            return real().update_preferences(user, update).await;
        }
        Ok(())
    }

    async fn unsubscribe(&self, token: &str) -> Result<UnsubscribeResult> {
        // A bad link fails as in production.
        let claim = crate::mail::read_token(token)?;
        let mut recorded = RecordedOperation::new(NotificationOperation::Unsubscribe);
        recorded.recipient = Some(claim.recipient.clone());
        recorded.kind = Some(Self::key_of(&claim.kind).await);
        self.push(recorded);
        if self.runs(NotificationOperation::Unsubscribe) {
            return real().unsubscribe(token).await;
        }
        Ok(UnsubscribeResult {
            outcome: UnsubscribeOutcome::Unsubscribed,
            kind: claim.kind,
            recipient: Some(claim.recipient),
        })
    }

    async fn sync_reminders(&self, subject: &ModelRef, kind: Option<&str>) -> Result<u64> {
        let kind = match kind {
            Some(kind) => Some(Self::key_of(kind).await),
            None => None,
        };
        self.subject_op(NotificationOperation::SyncReminders, subject, |recorded| {
            recorded.kind.clone_from(&kind);
        });
        if self.runs(NotificationOperation::SyncReminders) {
            return real().sync_reminders(subject, kind.as_deref()).await;
        }
        Ok(0)
    }

    async fn schedule_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        to: &Recipients,
        restart: bool,
    ) -> Result<Vec<NotificationReminder>> {
        let key = Self::key_of(kind).await;
        self.subject_op(NotificationOperation::ScheduleReminders, subject, |recorded| {
            recorded.kind = Some(key);
            recorded.restart = Some(restart);
        });
        if self.runs(NotificationOperation::ScheduleReminders) {
            return real().schedule_reminders(subject, kind, to, restart).await;
        }
        Ok(Vec::new())
    }

    async fn remind(
        &self,
        subject: &ModelRef,
        kind: &str,
        rule: &ReminderRule,
        to: &Recipients,
        data: &Map<String, Value>,
    ) -> Result<Vec<NotificationReminder>> {
        let key = Self::key_of(kind).await;
        self.subject_op(NotificationOperation::Remind, subject, |recorded| {
            recorded.kind = Some(key);
        });
        if self.runs(NotificationOperation::Remind) {
            return real().remind(subject, kind, rule, to, data).await;
        }
        Ok(Vec::new())
    }

    async fn cancel_reminders(
        &self,
        subject: &ModelRef,
        kind: Option<&str>,
        reason: CancelReason,
        recipient: Option<&ModelRef>,
    ) -> Result<u64> {
        let key = match kind {
            Some(kind) => Some(Self::key_of(kind).await),
            None => None,
        };
        self.subject_op(NotificationOperation::CancelReminders, subject, |recorded| {
            recorded.kind = key;
            recorded.recipient = recipient.cloned();
        });
        if self.runs(NotificationOperation::CancelReminders) {
            return real().cancel_reminders(subject, kind, reason, recipient).await;
        }
        Ok(0)
    }

    async fn snooze_reminders(
        &self,
        subject: &ModelRef,
        kind: &str,
        recipient: &ModelRef,
        until: Timestamp,
    ) -> Result<u64> {
        let key = Self::key_of(kind).await;
        self.subject_op(NotificationOperation::SnoozeReminders, subject, |recorded| {
            recorded.kind = Some(key);
            recorded.recipient = Some(recipient.clone());
            recorded.until = Some(until);
        });
        if self.runs(NotificationOperation::SnoozeReminders) {
            return real().snooze_reminders(subject, kind, recipient, until).await;
        }
        Ok(0)
    }

    async fn acknowledge(&self, subject: &ModelRef, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64> {
        let key = match kind {
            Some(kind) => Some(Self::key_of(kind).await),
            None => None,
        };
        self.subject_op(NotificationOperation::Acknowledge, subject, |recorded| {
            recorded.kind = key;
            recorded.recipient = by.cloned();
        });
        if self.runs(NotificationOperation::Acknowledge) {
            return real().acknowledge(subject, kind, by).await;
        }
        Ok(0)
    }

    async fn fire_due_reminders(&self, kind: Option<ReminderKind>) -> Result<(u64, u64)> {
        // Firing always runs, so a test sees the sends due reminders make (recorded, not sent).
        self.push(RecordedOperation::new(NotificationOperation::FireReminders));
        real().fire_due_reminders(kind).await
    }

    async fn backfill_reminders(&self, kind: &str) -> Result<u64> {
        let mut recorded = RecordedOperation::new(NotificationOperation::BackfillReminders);
        recorded.kind = Some(Self::key_of(kind).await);
        self.push(recorded);
        if self.runs(NotificationOperation::BackfillReminders) {
            return real().backfill_reminders(kind).await;
        }
        Ok(0)
    }

    async fn send_due_digests(&self) -> Result<u64> {
        self.push(RecordedOperation::new(NotificationOperation::SendDigests));
        if self.runs(NotificationOperation::SendDigests) {
            return real().send_due_digests().await;
        }
        Ok(0)
    }

    async fn dispatch_due_deliveries(&self) -> Result<u64> {
        self.push(RecordedOperation::new(NotificationOperation::DispatchDeliveries));
        if self.runs(NotificationOperation::DispatchDeliveries) {
            return real().dispatch_due_deliveries().await;
        }
        Ok(0)
    }

    async fn sweep(&self, only: Option<&[String]>) -> Result<SweepReport> {
        self.push(RecordedOperation::new(NotificationOperation::Sweep));
        if self.runs(NotificationOperation::Sweep) {
            return real().sweep(only).await;
        }
        Ok(SweepReport::default())
    }

    async fn prune(&self) -> Result<PruneReport> {
        self.push(RecordedOperation::new(NotificationOperation::Prune));
        if self.runs(NotificationOperation::Prune) {
            return real().prune().await;
        }
        Ok(PruneReport::default())
    }
}

impl NotificationsFake {
    fn inbox_op(&self, operation: NotificationOperation, recipient: &ModelRef, item: Option<crate::NotificationId>) {
        let mut recorded = RecordedOperation::new(operation);
        recorded.recipient = Some(recipient.clone());
        recorded.item = item;
        self.push(recorded);
    }

    fn user_op(&self, operation: NotificationOperation, user: &ModelRef, fill: impl FnOnce(&mut RecordedOperation)) {
        let mut recorded = RecordedOperation::new(operation);
        recorded.user = Some(user.clone());
        fill(&mut recorded);
        self.push(recorded);
    }

    fn subject_op(
        &self,
        operation: NotificationOperation,
        subject: &ModelRef,
        fill: impl FnOnce(&mut RecordedOperation),
    ) {
        let mut recorded = RecordedOperation::new(operation);
        recorded.subject = Some(subject.clone());
        fill(&mut recorded);
        self.push(recorded);
    }
}
