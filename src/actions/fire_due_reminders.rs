//! Fires due reminders and escalations (one kind, or both); (reminders, escalations) fired.

use crate::enums::ReminderKind;
use crate::error::Result;

/// Fires due reminders and escalations (one kind, or both); (reminders, escalations) fired.
#[derive(Debug, Clone, Copy, Default)]
pub struct FireDueReminders;

impl FireDueReminders {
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
    pub async fn execute(&self, kind: Option<ReminderKind>) -> Result<(u64, u64)> {
        Box::pin(crate::remind::fire_due(kind)).await
    }
}
