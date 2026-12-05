//! The package's closed sets, with the PHP twin's stored values.

use laravel::prelude::*;
use package_toolkit_for_rust_laravel::translation;
use serde::{Deserialize, Serialize};

use crate::NAMESPACE;

macro_rules! closed_set {
    (
        $(#[$meta:meta])*
        $name:ident, $group:expr, {
            $( $(#[$vmeta:meta])* $variant:ident = $value:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Enum)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $value)] $variant, )+
        }

        impl $name {
            /// Every case, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stored value.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $value, )+
                }
            }

            /// The case stored as `value`.
            #[must_use]
            pub fn from_value(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|case| case.as_str() == value)
            }

            /// The label in the current locale (`notifications::enums.<group>.<value>`), or the
            /// value itself for a set without labels.
            #[must_use]
            pub fn label(self) -> String {
                let group: Option<&str> = $group;
                match group {
                    Some(group) => translation::trans(&format!("{NAMESPACE}::enums.{group}.{}", self.as_str())),
                    None => self.as_str().to_owned(),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

closed_set!(
    /// Where a notification goes.
    Channel, Some("channel"), {
        /// The in-app inbox.
        Inbox = "inbox",
        /// Email.
        Mail = "mail",
    }
);

closed_set!(
    /// How urgent a type is: urgent bypasses quiet hours, low may be digested.
    Priority, Some("priority"), {
        /// May wait for a digest.
        Low = "low",
        /// The default.
        Normal = "normal",
        /// Never held for quiet hours.
        Urgent = "urgent",
    }
);

closed_set!(
    /// How often a user's digest goes out.
    DigestFrequency, Some("digest_frequency"), {
        /// No digest: digestible mail goes out on its own.
        Off = "off",
        /// Once a day.
        Daily = "daily",
        /// Once a week.
        Weekly = "weekly",
    }
);

closed_set!(
    /// When the mail of a collapsing window goes out.
    MailStrategy, Some("mail_strategy"), {
        /// The first event sends at once; the rest of the window folds into the inbox.
        Leading = "leading",
        /// One mail once the window has passed.
        Trailing = "trailing",
    }
);

closed_set!(
    /// A delivery row's state.
    DeliveryStatus, Some("delivery_status"), {
        /// Waiting for its `send_after`.
        Pending = "pending",
        /// Held for quiet hours.
        Held = "held",
        /// Parked for the recipient's digest.
        Digest = "digest",
        /// Claimed by a worker.
        Sending = "sending",
        /// Sent.
        Sent = "sent",
        /// Cancelled (see `cancel_reason`).
        Cancelled = "cancelled",
        /// Gave up after the last attempt.
        Failed = "failed",
        /// No address, suppressed or rate limited for good.
        Undeliverable = "undeliverable",
    }
);

impl DeliveryStatus {
    /// Waiting to go out (pending, held, or parked for a digest).
    #[must_use]
    pub fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::Held | Self::Digest)
    }

    /// Done for good.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Sent | Self::Cancelled | Self::Failed | Self::Undeliverable)
    }
}

closed_set!(
    /// A reminder row's state.
    ReminderStatus, Some("reminder_status"), {
        /// Waiting for its `due_at`.
        Pending = "pending",
        /// Claimed by a worker.
        Firing = "firing",
        /// Fired.
        Sent = "sent",
        /// Cancelled (see `cancel_reason`).
        Cancelled = "cancelled",
        /// Skipped: late, gone, no access or condition false.
        Skipped = "skipped",
    }
);

closed_set!(
    /// What a reminder row is.
    ReminderKind, None, {
        /// A rule's or a manual reminder.
        Reminder = "reminder",
        /// An escalation level.
        Escalation = "escalation",
    }
);

closed_set!(
    /// Why a delivery or reminder was cancelled or skipped.
    CancelReason, None, {
        /// The recipient is gone.
        RecipientGone = "recipient_gone",
        /// The type is no longer registered.
        UnknownType = "unknown_type",
        /// The rule is no longer declared.
        UnknownRule = "unknown_rule",
        /// The subject is gone.
        SubjectGone = "subject_gone",
        /// The subject was deleted.
        SubjectDeleted = "subject_deleted",
        /// The recipient can no longer see the subject.
        NoAccess = "no_access",
        /// The recipient muted the channel.
        Muted = "muted",
        /// Revoked by the host.
        Revoked = "revoked",
        /// The anchor attribute was cleared.
        AnchorCleared = "anchor_cleared",
        /// The due time passed while the anchor moved.
        Passed = "passed",
        /// The rule's condition no longer holds.
        Condition = "condition",
        /// Acknowledged.
        Acknowledged = "acknowledged",
        /// Replaced by a newer schedule.
        Replaced = "replaced",
        /// Cancelled by the host.
        Cancelled = "cancelled",
        /// Fired too late (past `reminders.max_lateness`).
        Late = "late",
        /// The mail transport failed.
        Transport = "transport",
        /// Rendering failed.
        Render = "render",
        /// Unknown.
        Unknown = "unknown",
        /// The stored payload is unreadable.
        Payload = "payload",
        /// The recipient has no mail address.
        NoAddress = "no_address",
        /// The address is on the suppression list.
        Suppressed = "suppressed",
        /// Rate limited, and the policy drops.
        RateLimited = "rate_limited",
    }
);

closed_set!(
    /// A digest run's state.
    DigestRunStatus, None, {
        /// Waiting for its slot.
        Pending = "pending",
        /// Claimed by a worker.
        Sending = "sending",
        /// Sent.
        Sent = "sent",
        /// Nothing left to send.
        Empty = "empty",
        /// Gave up.
        Failed = "failed",
    }
);

closed_set!(
    /// What the inbox step did for one recipient.
    InboxOutcome, None, {
        /// A new item.
        Created = "created",
        /// Folded into an open item.
        Collapsed = "collapsed",
        /// Muted by the recipient.
        Muted = "muted",
        /// The type has no inbox channel.
        NotInChannels = "not_in_channels",
        /// The recipient can't see the subject.
        NoAccess = "no_access",
        /// A replay of an idempotency key.
        Duplicate = "duplicate",
        /// Handed to a fan-out job.
        Queued = "queued",
    }
);

closed_set!(
    /// What the mail step did for one recipient.
    MailOutcome, None, {
        /// A delivery waiting to send.
        Pending = "pending",
        /// Held for quiet hours.
        Held = "held",
        /// Parked for the digest.
        Digest = "digest",
        /// Folded into an open delivery.
        Folded = "folded",
        /// Already mailed in this window.
        Deduplicated = "deduplicated",
        /// Muted by the recipient.
        Muted = "muted",
        /// The type has no mail channel.
        NotInChannels = "not_in_channels",
        /// The recipient can't see the subject.
        NoAccess = "no_access",
        /// A replay of an idempotency key.
        Duplicate = "duplicate",
        /// Handed to a fan-out job.
        Queued = "queued",
    }
);

closed_set!(
    /// What redeeming an unsubscribe link did.
    UnsubscribeOutcome, None, {
        /// The type's mail is now off.
        Unsubscribed = "unsubscribed",
        /// It already was.
        AlreadyUnsubscribed = "already_unsubscribed",
        /// The type is mandatory: left on.
        Required = "required",
        /// The recipient or the type is gone.
        Gone = "gone",
    }
);

closed_set!(
    /// An operation the fake records (the PHP `NotificationOperation`).
    NotificationOperation, None, {
        /// A send.
        Send = "send",
        /// An item marked read.
        MarkRead = "mark_read",
        /// An item marked unread.
        MarkUnread = "mark_unread",
        /// Every item marked read.
        MarkAllRead = "mark_all_read",
        /// An item archived.
        Archive = "archive",
        /// An item unarchived.
        Unarchive = "unarchive",
        /// An item deleted.
        Delete = "delete",
        /// Items revoked.
        Revoke = "revoke",
        /// A type preference set.
        SetPreference = "set_preference",
        /// A category preference set.
        SetCategoryPreference = "set_category_preference",
        /// Preferences reset.
        ResetPreferences = "reset_preferences",
        /// The digest set.
        SetDigest = "set_digest",
        /// Quiet hours set.
        SetQuietHours = "set_quiet_hours",
        /// The timezone set.
        SetTimezone = "set_timezone",
        /// Preferences updated at once.
        UpdatePreferences = "update_preferences",
        /// Reminders synced.
        SyncReminders = "sync_reminders",
        /// Reminders scheduled.
        ScheduleReminders = "schedule_reminders",
        /// A manual reminder.
        Remind = "remind",
        /// Reminders cancelled.
        CancelReminders = "cancel_reminders",
        /// Reminders snoozed.
        SnoozeReminders = "snooze_reminders",
        /// Reminders acknowledged.
        Acknowledge = "acknowledge",
        /// Due reminders fired.
        FireReminders = "fire_reminders",
        /// Reminders backfilled.
        BackfillReminders = "backfill_reminders",
        /// Due digests sent.
        SendDigests = "send_digests",
        /// Due deliveries dispatched.
        DispatchDeliveries = "dispatch_deliveries",
        /// A sweep.
        Sweep = "sweep",
        /// A prune.
        Prune = "prune",
        /// An inbox message.
        InboxMessage = "inbox_message",
        /// A subject deleted.
        SubjectDeleted = "subject_deleted",
        /// An unsubscribe redeemed.
        Unsubscribe = "unsubscribe",
    }
);
