//! Snoozes a recipient's repeating chains of a type until an instant; the count moved.

use crate::error::Result;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Snoozes a recipient's repeating chains of a type until an instant; the count moved.
#[derive(Debug, Clone, Copy, Default)]
pub struct SnoozeReminders;

impl SnoozeReminders {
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
    pub async fn execute(&self, subject: &ModelRef, kind: &str, recipient: &ModelRef, until: Timestamp) -> Result<u64> {
        crate::remind::snooze(&crate::host::require(subject).await?, kind, recipient, until).await
    }
}
