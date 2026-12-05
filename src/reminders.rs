//! Reminder rules: `Reminder::before/after(attribute, offsets)`, `Reminder::at(when)` and
//! `Reminder::every(interval)`, with recipients, conditions, escalations and repeats. A builder
//! mistake is kept on the rule and reported when the type registers (PHP throws at once).

use std::fmt;
use std::sync::Arc;

use laravel::time::Timestamp;

use crate::error::{NotificationsError, Result};
use crate::host::Host;
use crate::recipients::Recipients;
use crate::time::{Duration, Repeat, format_utc};
use crate::types::NotificationType;

/// Which way a rule's offsets point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Before the anchor.
    Before,
    /// After the anchor.
    After,
    /// At a fixed instant (ad-hoc schedules only).
    At,
    /// Repeating.
    Every,
}

impl Direction {
    /// The rule-key word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
            Self::At => "at",
            Self::Every => "every",
        }
    }
}

/// An escalation level: after a delay (or a number of repeats), to recipients, optionally as
/// another type about the same subject.
#[derive(Clone, Debug)]
pub struct EscalationRule {
    /// The delay after the reminder fired.
    pub after: Duration,
    /// Who it goes to.
    pub to: Recipients,
    /// The type it sends, when not the reminder's own.
    pub kind: Option<String>,
    /// After this many reminders of a repeating rule.
    pub after_reminders: Option<i64>,
}

type Condition = Arc<dyn Fn(&Host) -> bool + Send + Sync>;
type Until = Arc<dyn Fn(&Host) -> Option<Timestamp> + Send + Sync>;

/// A reminder rule of a type.
#[derive(Clone)]
#[must_use]
pub struct ReminderRule {
    pub(crate) direction: Direction,
    pub(crate) attribute: Option<String>,
    pub(crate) offsets: Vec<String>,
    pub(crate) at: Option<Timestamp>,
    key: Option<String>,
    to: Option<Recipients>,
    condition: Option<Condition>,
    escalations: Vec<EscalationRule>,
    acknowledged_on_read: bool,
    rearm: bool,
    every: Option<Duration>,
    from: Option<String>,
    starting_after: Option<Duration>,
    times: Option<i64>,
    until: Option<Until>,
    problem: Option<NotificationsError>,
}

impl fmt::Debug for ReminderRule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReminderRule")
            .field("rule", &self.rule_key())
            .field("offsets", &self.offsets)
            .finish_non_exhaustive()
    }
}

/// Builds reminder rules (PHP `Reminder`).
#[derive(Debug, Clone, Copy)]
pub struct Reminder;

impl Reminder {
    /// Before the `attribute` instant, by each offset (`P7D`, `1 day`).
    pub fn before<I, S>(attribute: &str, offsets: I) -> ReminderRule
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ReminderRule::new(
            Direction::Before,
            Some(attribute),
            offsets.into_iter().map(Into::into).collect(),
            None,
        )
    }

    /// After the `attribute` instant, by each offset.
    pub fn after<I, S>(attribute: &str, offsets: I) -> ReminderRule
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ReminderRule::new(
            Direction::After,
            Some(attribute),
            offsets.into_iter().map(Into::into).collect(),
            None,
        )
    }

    /// At `when` (ad-hoc schedules only).
    pub fn at(when: Timestamp) -> ReminderRule {
        ReminderRule::new(Direction::At, None, Vec::new(), Some(when))
    }

    /// Every `interval` (`P7D`, `7 days`), from when it is scheduled or from an attribute.
    pub fn every(interval: &str) -> ReminderRule {
        let mut rule = ReminderRule::new(Direction::Every, None, Vec::new(), None);
        match Duration::lenient(interval) {
            Some(every) => rule.every = Some(every),
            None => {
                rule.problem = Some(NotificationsError::InvalidRepeat {
                    reason: format!("the interval \"{interval}\" is not a positive duration such as P7D or \"7 days\""),
                });
            }
        }
        rule
    }
}

impl ReminderRule {
    fn new(direction: Direction, attribute: Option<&str>, offsets: Vec<String>, at: Option<Timestamp>) -> Self {
        Self {
            direction,
            attribute: attribute.map(str::to_owned),
            offsets,
            at,
            key: None,
            to: None,
            condition: None,
            escalations: Vec::new(),
            acknowledged_on_read: false,
            rearm: true,
            every: None,
            from: None,
            starting_after: None,
            times: None,
            until: None,
            problem: None,
        }
    }

    fn fail(mut self, reason: impl Into<String>) -> Self {
        if self.problem.is_none() {
            self.problem = Some(NotificationsError::InvalidRepeat { reason: reason.into() });
        }
        self
    }

    // The rule travels back either way: a builder step on a non-repeating rule records its problem.
    #[allow(clippy::result_large_err)]
    fn repeat_only(self, method: &str) -> Result<Self, Self> {
        if self.every.is_none() {
            return Err(self.fail(format!("{method}() is for repeating rules (Reminder::every())")));
        }
        Ok(self)
    }

    /// A repeating rule's anchor attribute (default: when it is scheduled).
    pub fn from(self, attribute: &str) -> Self {
        match self.repeat_only("from") {
            Ok(mut rule) => {
                rule.from = Some(attribute.to_owned());
                rule
            }
            Err(rule) => rule,
        }
    }

    /// A repeating rule's first delay (default: the interval).
    pub fn starting_after(self, delay: &str) -> Self {
        match self.repeat_only("startingAfter") {
            Ok(mut rule) => {
                match Duration::iso(delay).or_else(|| Duration::lenient(delay)) {
                    Some(duration) if duration.total_seconds() >= 0 => rule.starting_after = Some(duration),
                    _ => return rule.fail(format!("the first delay \"{delay}\" is not a duration of zero or more")),
                }
                rule
            }
            Err(rule) => rule,
        }
    }

    /// At most `max` reminders.
    pub fn times(self, max: i64) -> Self {
        match self.repeat_only("times") {
            Ok(mut rule) => {
                if max < 1 {
                    return rule.fail("times() needs at least 1");
                }
                rule.times = Some(max);
                rule
            }
            Err(rule) => rule,
        }
    }

    /// No reminder after `end`.
    pub fn until(self, end: Timestamp) -> Self {
        self.until_with(move |_| Some(end))
    }

    /// No reminder after the instant `end` reads from the subject.
    pub fn until_with(self, end: impl Fn(&Host) -> Option<Timestamp> + Send + Sync + 'static) -> Self {
        match self.repeat_only("until") {
            Ok(mut rule) => {
                rule.until = Some(Arc::new(end));
                rule
            }
            Err(rule) => rule,
        }
    }

    /// An explicit rule key (rules sharing an attribute and direction need one).
    pub fn key(mut self, key: &str) -> Self {
        self.key = Some(key.to_owned());
        self
    }

    /// Who it goes to. A rule without recipients is a template for
    /// [`ForSubject::schedule`](crate::ForSubject::schedule) and never schedules on its own.
    pub fn to(mut self, recipients: impl Into<Recipients>) -> Self {
        self.to = Some(recipients.into());
        self
    }

    /// Fires only while `condition` holds for the subject.
    pub fn when(mut self, condition: impl Fn(&Host) -> bool + Send + Sync + 'static) -> Self {
        self.condition = Some(Arc::new(condition));
        self
    }

    /// Escalates `after` (`P1D`) to `to`, optionally as another type.
    pub fn escalate(mut self, after: &str, to: impl Into<Recipients>, kind: Option<&str>) -> Self {
        match Duration::lenient(after) {
            Some(delay) => self.escalations.push(EscalationRule {
                after: delay,
                to: to.into(),
                kind: kind.map(str::to_owned),
                after_reminders: None,
            }),
            None => {
                if self.problem.is_none() {
                    self.problem = Some(NotificationsError::InvalidEscalationDelay {
                        value: after.to_owned(),
                    });
                }
            }
        }
        self
    }

    /// Escalates after `count` reminders of a repeating rule.
    pub fn escalate_after(mut self, count: i64, to: impl Into<Recipients>, kind: Option<&str>) -> Self {
        let Some(every) = self.every else {
            return self.fail("escalating after a number of reminders needs Reminder::every()");
        };
        if count < 1 {
            return self.fail("escalate() after a number of reminders needs at least 1");
        }
        self.escalations.push(EscalationRule {
            after: every,
            to: to.into(),
            kind: kind.map(str::to_owned),
            after_reminders: Some(count),
        });
        self
    }

    /// Reading the inbox item acknowledges the reminder (stops its escalation).
    pub fn acknowledged_on_read(mut self, on: bool) -> Self {
        self.acknowledged_on_read = on;
        self
    }

    /// Whether a changed anchor schedules again (default: yes).
    pub fn rearm(mut self, rearm: bool) -> Self {
        self.rearm = rearm;
        self
    }

    /// The rule key: explicit, `at:<Y-m-d H:i:s>`, `<from|scheduled>:every` or
    /// `<attribute>:<direction>`.
    #[must_use]
    pub fn rule_key(&self) -> String {
        if let Some(key) = &self.key {
            return key.clone();
        }
        match self.direction {
            Direction::At => format!("at:{}", self.at.map_or_else(|| "-".to_owned(), format_utc)),
            Direction::Every => format!("{}:every", self.from.as_deref().unwrap_or("scheduled")),
            direction => format!("{}:{}", self.attribute.as_deref().unwrap_or(""), direction.as_str()),
        }
    }

    /// Whether it repeats.
    #[must_use]
    pub fn repeats(&self) -> bool {
        self.every.is_some()
    }

    /// The repeat schedule.
    #[must_use]
    pub fn repeat(&self) -> Option<Repeat> {
        Some(Repeat {
            every: self.every?,
            starting_after: self.starting_after,
        })
    }

    /// The interval (`P7D`).
    #[must_use]
    pub fn interval(&self) -> Option<String> {
        self.every.map(|every| every.to_iso())
    }

    /// The repeating rule's anchor attribute.
    #[must_use]
    pub fn anchor_attribute(&self) -> Option<&str> {
        self.from.as_deref()
    }

    /// The anchor attribute of a before/after rule.
    #[must_use]
    pub fn attribute(&self) -> Option<&str> {
        self.attribute.as_deref()
    }

    /// The direction.
    #[must_use]
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// The fixed instant of an `at` rule.
    #[must_use]
    pub fn at_instant(&self) -> Option<Timestamp> {
        self.at
    }

    /// At most this many reminders.
    #[must_use]
    pub fn max_times(&self) -> Option<i64> {
        self.times
    }

    /// The end for `subject`.
    #[must_use]
    pub fn end_for(&self, subject: &Host) -> Option<Timestamp> {
        self.until.as_ref().and_then(|until| until(subject))
    }

    /// Whether it has an explicit key.
    #[must_use]
    pub fn has_explicit_key(&self) -> bool {
        self.key.is_some()
    }

    /// Its recipients.
    #[must_use]
    pub fn recipients(&self) -> Option<&Recipients> {
        self.to.as_ref()
    }

    /// Its escalation levels.
    #[must_use]
    pub fn escalation_rules(&self) -> &[EscalationRule] {
        &self.escalations
    }

    /// Whether reading acknowledges it.
    #[must_use]
    pub fn is_acknowledged_on_read(&self) -> bool {
        self.acknowledged_on_read
    }

    /// Whether a condition gates the rule.
    #[must_use]
    pub fn has_condition(&self) -> bool {
        self.condition.is_some()
    }

    /// The builder mistake kept on the rule, if any.
    #[must_use]
    pub fn problem(&self) -> Option<NotificationsError> {
        self.problem.clone()
    }

    /// Whether it re-arms.
    #[must_use]
    pub fn rearms(&self) -> bool {
        self.rearm
    }

    /// Whether its condition holds for `subject`.
    #[must_use]
    pub fn holds(&self, subject: &Host) -> bool {
        self.condition.as_ref().is_none_or(|condition| condition(subject))
    }

    /// The signed offsets (`-P7D`, `P1D`); `None` for an unreadable one.
    #[must_use]
    pub fn signed_offsets(&self) -> Vec<Option<String>> {
        self.offsets
            .iter()
            .map(|offset| {
                Duration::lenient(offset).map(|duration| {
                    format!(
                        "{}{}",
                        if self.direction == Direction::Before { "-" } else { "" },
                        duration.to_iso()
                    )
                })
            })
            .collect()
    }
}

/// Checks a type's rules (PHP `TypeRegistry::validateReminders`).
pub(crate) fn validate_rules(kind: &dyn NotificationType) -> Result<()> {
    let rules = kind.reminders();
    if rules.is_empty() {
        return Ok(());
    }
    let key = kind.key();
    let invalid = |reason: &str| NotificationsError::InvalidReminder {
        kind: key.to_owned(),
        reason: reason.to_owned(),
    };
    if kind.subject().is_none() {
        return Err(invalid("reminders need a subject() class"));
    }
    let mut seen = std::collections::HashSet::new();
    for rule in &rules {
        if let Some(problem) = &rule.problem {
            return Err(problem.clone());
        }
        if rule.repeats() {
            if rule
                .from
                .as_deref()
                .is_some_and(|attribute| attribute.trim().is_empty())
            {
                return Err(invalid("the anchor attribute is empty"));
            }
            let rule_key = rule.rule_key();
            if rule_key.len() > 100 || !seen.insert(rule_key) {
                return Err(invalid(
                    "rule keys must be unique per type (set ->key() on repeating rules sharing an anchor)",
                ));
            }
            continue;
        }
        if rule.direction == Direction::At {
            return Err(invalid("Reminder::at() is for ad-hoc schedules only"));
        }
        if rule
            .attribute
            .as_deref()
            .is_none_or(|attribute| attribute.trim().is_empty())
        {
            return Err(invalid("the anchor attribute is empty"));
        }
        if rule.offsets.is_empty() || rule.offsets.len() > 25 {
            return Err(invalid("a rule needs between 1 and 25 offsets"));
        }
        if rule.signed_offsets().iter().any(Option::is_none) {
            return Err(invalid("every offset must be a positive ISO-8601 duration"));
        }
        let rule_key = rule.rule_key();
        if rule_key.len() > 100 || !seen.insert(rule_key) {
            return Err(invalid(
                "rule keys must be unique per type (set ->key() on rules sharing an attribute and direction)",
            ));
        }
    }
    Ok(())
}
