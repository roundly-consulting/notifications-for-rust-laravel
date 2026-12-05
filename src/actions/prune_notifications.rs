//! Deletes old inbox items, deliveries, digest runs, reminders and receipts.

use crate::data::PruneReport;
use crate::error::Result;

/// Deletes old inbox items, deliveries, digest runs, reminders and receipts.
#[derive(Debug, Clone, Copy, Default)]
pub struct PruneNotifications;

impl PruneNotifications {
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
    pub async fn execute(&self) -> Result<PruneReport> {
        crate::maintenance::prune().await
    }
}
