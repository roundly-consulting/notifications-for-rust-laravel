//! Schedules a type's reminder rules for a subject to recipients (`restart` restarts finished chains).

use crate::error::Result;
use crate::models::NotificationReminder;
use crate::recipients::Recipients;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Schedules a type's reminder rules for a subject to recipients (`restart` restarts finished chains).
#[derive(Debug, Clone, Copy, Default)]
pub struct ScheduleReminders;

impl ScheduleReminders {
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
        to: &Recipients,
        restart: bool,
    ) -> Result<Vec<NotificationReminder>> {
        Box::pin(crate::remind::schedule(
            &crate::host::require(subject).await?,
            kind,
            to,
            restart,
        ))
        .await
    }
}
