//! The package's errors (the PHP twin's exception family): each carries the PHP error code and
//! HTTP status, and its message is the translated `notifications::exceptions.*` line.

use package_toolkit_for_rust_laravel::translation;

use crate::NAMESPACE;

/// Everything the package can fail with.
#[derive(Debug, Clone, thiserror::Error, laravel::errors::Status)]
pub enum NotificationsError {
    /// No type is registered under the key.
    #[error("{}", line("unknown_type", &[("type", kind)]))]
    #[status(422)]
    UnknownType {
        /// The key.
        kind: String,
    },
    /// No registered type uses the category.
    #[error("{}", line("unknown_notification_category", &[("category", category)]))]
    #[status(422)]
    UnknownCategory {
        /// The category.
        category: String,
    },
    /// A type definition is invalid.
    #[error("{}", type_line(*problem, kind, category.as_deref()))]
    #[status(422)]
    InvalidType {
        /// The key.
        kind: String,
        /// What is wrong.
        problem: TypeProblem,
        /// The category, for [`TypeProblem::Category`].
        category: Option<String>,
    },
    /// Two types share a key.
    #[error("{}", line("duplicate_type", &[("type", kind), ("first", first), ("second", second)]))]
    #[status(422)]
    DuplicateType {
        /// The key.
        kind: String,
        /// The first registration.
        first: String,
        /// The second.
        second: String,
    },
    /// The subject is not the type's subject model.
    #[error("{}", line("invalid_subject", &[("type", kind), ("expected", expected), ("given", given)]))]
    #[status(422)]
    InvalidSubject {
        /// The key.
        kind: String,
        /// The expected morph name.
        expected: String,
        /// The given morph name.
        given: String,
    },
    /// The type has no subject, but one was given.
    #[error("{}", line("unexpected_subject", &[("type", kind), ("given", given)]))]
    #[status(422)]
    UnexpectedSubject {
        /// The key.
        kind: String,
        /// The given morph name.
        given: String,
    },
    /// The type needs a subject here.
    #[error("{}", line("subject_required", &[("type", kind)]))]
    #[status(422)]
    SubjectRequired {
        /// The key.
        kind: String,
    },
    /// A reminder rule is invalid.
    #[error("{}", line("invalid_reminder", &[("type", kind), ("reason", reason)]))]
    #[status(422)]
    InvalidReminder {
        /// The key.
        kind: String,
        /// Why.
        reason: String,
    },
    /// A repeating rule is invalid.
    #[error("{}", line("invalid_repeat", &[("reason", reason)]))]
    #[status(422)]
    InvalidRepeat {
        /// Why.
        reason: String,
    },
    /// A snooze is invalid.
    #[error("{}", line("invalid_snooze", &[("type", kind), ("reason", reason)]))]
    #[status(422)]
    InvalidSnooze {
        /// The key.
        kind: String,
        /// Why.
        reason: String,
    },
    /// An escalation level sends a type that is unknown or about another subject.
    #[error("{}", line("invalid_escalation_type", &[("type", kind), ("escalation", escalation)]))]
    #[status(422)]
    InvalidEscalationType {
        /// The key.
        kind: String,
        /// The escalation's type.
        escalation: String,
    },
    /// An escalation delay is not a positive duration.
    #[error("{}", line("invalid_escalation_delay", &[("value", value)]))]
    #[status(422)]
    InvalidEscalationDelay {
        /// The value.
        value: String,
    },
    /// A recipient is not a registered model.
    #[error("A recipient must be a model registered with NotificationsServiceProvider::model(), {given} given.")]
    #[status(422)]
    InvalidRecipient {
        /// What was given.
        given: String,
    },
    /// The data is not plain JSON.
    #[error("{}", line("invalid_data", &[("path", path)]))]
    #[status(422)]
    InvalidData {
        /// Where.
        path: String,
    },
    /// The data is too large.
    #[error("{}", line("data_too_large", &[("bytes", &bytes.to_string()), ("max", &max.to_string())]))]
    #[status(422)]
    DataTooLarge {
        /// Its size.
        bytes: usize,
        /// The limit.
        max: usize,
    },
    /// The context is neither a model nor a valid key.
    #[error("{}", line("invalid_context", &[]))]
    #[status(422)]
    InvalidContext,
    /// Not a channel.
    #[error("{}", line("unknown_channel", &[("channel", channel)]))]
    #[status(422)]
    UnknownChannel {
        /// The value.
        channel: String,
    },
    /// A mandatory type can't be switched off.
    #[error("{}", line("mandatory_notification", &[("type", kind)]))]
    #[status(422)]
    MandatoryNotification {
        /// The key.
        kind: String,
    },
    /// A locked channel can't be switched off.
    #[error("{}", line("notification_channel_locked", &[("type", kind), ("channel", channel)]))]
    #[status(422)]
    ChannelLocked {
        /// The key.
        kind: String,
        /// The channel's label.
        channel: String,
    },
    /// A category's locked channel can't be switched off.
    #[error("{}", line("notification_category_channel_locked", &[("category", category), ("channel", channel)]))]
    #[status(422)]
    CategoryChannelLocked {
        /// The category.
        category: String,
        /// The channel's label.
        channel: String,
    },
    /// The type has no channel that can be switched off.
    #[error("{}", line("notification_nothing_to_mute", &[("type", kind)]))]
    #[status(422)]
    NothingToMute {
        /// The key.
        kind: String,
    },
    /// Not a timezone.
    #[error("{}", line("invalid_timezone", &[("value", value)]))]
    #[status(422)]
    InvalidTimezone {
        /// The value.
        value: String,
    },
    /// Quiet hours start and end at the same time.
    #[error("{}", line("invalid_quiet_hours", &[]))]
    #[status(422)]
    InvalidQuietHours,
    /// Not an `HH:MM` time.
    #[error("{}", line("invalid_time", &[("value", value)]))]
    #[status(422)]
    InvalidTime {
        /// The value.
        value: String,
    },
    /// Another write holds the user's preferences lock.
    #[error("{}", line("preferences_locked", &[]))]
    #[status(423)]
    PreferencesLocked,
    /// A group can't list its members.
    #[error(
        "{group} cannot list its members: implement NotificationModel::notification_members or bind a ResolvesGroupMembers."
    )]
    #[status(422)]
    UnresolvableRecipients {
        /// The group, as `morph:id`.
        group: String,
    },
    /// A type with a subject doesn't check access.
    #[error(
        "The notification type \"{kind}\" has the subject {subject} but no access check: implement NotificationType::can_access."
    )]
    #[status(500)]
    MissingAccessCheck {
        /// The key.
        kind: String,
        /// The subject's morph name.
        subject: String,
    },
    /// Recipients defined by a closure can't be stored.
    #[error("{}", line("unstorable_recipients", &[]))]
    #[status(422)]
    UnstorableRecipients,
    /// A resolver's arguments can't be stored.
    #[error("{}", line("unstorable_resolver", &[("resolver", resolver)]))]
    #[status(422)]
    UnstorableResolver {
        /// The resolver.
        resolver: String,
    },
    /// `Recipients::using(name, …)` names no registered resolver (PHP's container fails to build
    /// the class). A developer error, so the message is English.
    #[error("No recipient resolver is registered under [{resolver}].")]
    #[status(500)]
    UnknownResolver {
        /// The name.
        resolver: String,
    },
    /// An unsubscribe token is tampered, foreign or expired.
    #[error("{}", line("invalid_unsubscribe_token", &[]))]
    #[status(403)]
    InvalidUnsubscribeToken,
    /// The item is not in this inbox.
    #[error("{}", line("inbox_item_not_found", &[]))]
    #[status(404)]
    InboxItemNotFound,
    /// The subject names no owner.
    #[error("{}", line("no_owner", &[("subject", subject)]))]
    #[status(422)]
    NoOwner {
        /// The subject, as `morph:id`.
        subject: String,
    },
    /// `Recipients::owner()` without a subject.
    #[error("{}", line("no_owner_subject", &[]))]
    #[status(422)]
    NoOwnerSubject,
    /// A configuration value is invalid.
    #[error("{0}")]
    #[status(500)]
    InvalidConfiguration(String),
    /// A framework error.
    #[error("{0}")]
    Framework(laravel::Error),
}

/// What is wrong with a type definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeProblem {
    /// The key.
    Key,
    /// The category.
    Category,
    /// Digestible but not low priority.
    Digestible,
    /// The window.
    Window,
    /// No channels.
    Channels,
    /// The subject is not a registered model.
    Subject,
}

impl TypeProblem {
    const fn line(self) -> &'static str {
        match self {
            Self::Key => "invalid_type_key",
            Self::Category => "invalid_type_category",
            Self::Digestible => "invalid_type_digestible",
            Self::Window => "invalid_type_window",
            Self::Channels => "invalid_type_channels",
            Self::Subject => "invalid_type_subject",
        }
    }
}

/// A type problem's line. The PHP subject line names Eloquent, so Rust words its own (developer
/// errors stay English, like every unlocalised developer error).
fn type_line(problem: TypeProblem, kind: &str, category: Option<&str>) -> String {
    if problem == TypeProblem::Subject {
        return format!(
            "The subject of the notification type \"{kind}\" must be a model registered with NotificationsServiceProvider::model()."
        );
    }
    line(problem.line(), &[("type", kind), ("category", category.unwrap_or(""))])
}

fn line(key: &str, replace: &[(&str, &str)]) -> String {
    translation::trans_with(&format!("{NAMESPACE}::exceptions.{key}"), replace)
}

impl NotificationsError {
    /// The PHP twin's error code (`inbox_item_not_found`, `invalid_data`, …).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownType { .. } => "unknown_type",
            Self::UnknownCategory { .. } => "unknown_notification_category",
            Self::InvalidType { .. } => "invalid_type",
            Self::DuplicateType { .. } => "duplicate_type",
            Self::InvalidSubject { .. } | Self::UnexpectedSubject { .. } | Self::SubjectRequired { .. } => {
                "invalid_subject"
            }
            Self::InvalidReminder { .. }
            | Self::InvalidRepeat { .. }
            | Self::InvalidSnooze { .. }
            | Self::InvalidEscalationType { .. }
            | Self::InvalidEscalationDelay { .. } => "invalid_reminder",
            Self::InvalidRecipient { .. } => "invalid_recipient",
            Self::InvalidData { .. }
            | Self::DataTooLarge { .. }
            | Self::InvalidContext
            | Self::UnknownChannel { .. } => "invalid_data",
            Self::MandatoryNotification { .. } => "mandatory_notification",
            Self::ChannelLocked { .. } | Self::CategoryChannelLocked { .. } | Self::NothingToMute { .. } => {
                "notification_channel_locked"
            }
            Self::InvalidTimezone { .. } => "invalid_timezone",
            Self::InvalidQuietHours | Self::InvalidTime { .. } => "invalid_quiet_hours",
            Self::PreferencesLocked => "preferences_locked",
            Self::UnresolvableRecipients { .. } => "unresolvable_recipients",
            Self::MissingAccessCheck { .. } => "missing_access_check",
            Self::UnstorableRecipients | Self::UnstorableResolver { .. } => "unstorable_recipients",
            Self::UnknownResolver { .. } => "unknown_resolver",
            Self::InvalidUnsubscribeToken => "invalid_unsubscribe_token",
            Self::InboxItemNotFound => "inbox_item_not_found",
            Self::NoOwner { .. } | Self::NoOwnerSubject => "no_owner",
            Self::InvalidConfiguration(_) => "invalid_configuration",
            Self::Framework(_) => "framework",
        }
    }

    /// The HTTP status the PHP twin answers with.
    #[must_use]
    pub fn http_status(&self) -> u16 {
        match self {
            Self::InboxItemNotFound => 404,
            Self::InvalidUnsubscribeToken => 403,
            Self::PreferencesLocked => 423,
            Self::MissingAccessCheck { .. }
            | Self::UnknownResolver { .. }
            | Self::InvalidConfiguration(_)
            | Self::Framework(_) => 500,
            _ => 422,
        }
    }

    /// The package error inside `error`, or `error` as a framework error.
    #[must_use]
    pub fn lift(error: laravel::Error) -> Self {
        error.downcast_ref::<Self>().cloned().unwrap_or(Self::Framework(error))
    }

    /// The error as a framework error, unwrapping a database error it wrapped, so a transaction
    /// still sees a deadlock (and retries) or a unique violation underneath.
    pub(crate) fn into_framework(self) -> laravel::Error {
        match self {
            Self::Framework(inner) => inner,
            other => laravel::Error::from(other),
        }
    }

    /// Whether a unique index refused the write.
    pub(crate) fn is_unique_violation(&self) -> bool {
        matches!(self, Self::Framework(error) if laravel::db::is_unique_violation(error))
    }
}

impl From<laravel::Error> for NotificationsError {
    fn from(error: laravel::Error) -> Self {
        Self::lift(error)
    }
}

impl From<options_for_rust_laravel::OptionsError> for NotificationsError {
    fn from(error: options_for_rust_laravel::OptionsError) -> Self {
        Self::Framework(laravel::Error::from(error))
    }
}

/// The package's result.
pub type Result<T, E = NotificationsError> = std::result::Result<T, E>;
