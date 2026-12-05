//! Re-reads a subject's anchors and moves, cancels or re-arms its reminders; the count changed.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Re-reads a subject's anchors and moves, cancels or re-arms its reminders; the count changed.
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncReminders;

impl SyncReminders {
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
    pub async fn execute(&self, subject: &ModelRef, kind: Option<&str>) -> Result<u64> {
        crate::remind::sync(&crate::host::require(subject).await?, kind).await
    }
}
