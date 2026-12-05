//! Schedules an ad-hoc reminder for a subject.

use crate::error::Result;
use crate::models::NotificationReminder;
use crate::recipients::Recipients;
use crate::reminders::ReminderRule;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value};

/// Schedules an ad-hoc reminder for a subject.
#[derive(Debug, Clone, Copy, Default)]
pub struct Remind;

impl Remind {
    /// The action.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Runs it.
    ///
    /// # Errors
    ///
    /// Fails with the package error for invalid input, or a framework error.
    pub async fn execute(
        &self,
        subject: &ModelRef,
        kind: &str,
        rule: &ReminderRule,
        to: &Recipients,
        data: &Map<String, Value>,
    ) -> Result<Vec<NotificationReminder>> {
        crate::remind::remind(&crate::host::require(subject).await?, kind, rule, to, data).await
    }
}
