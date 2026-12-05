//! Hands due mail deliveries to jobs; the count dispatched.

use crate::error::Result;

/// Hands due mail deliveries to jobs; the count dispatched.
#[derive(Debug, Clone, Copy, Default)]
pub struct DispatchDueDeliveries;

impl DispatchDueDeliveries {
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
    pub async fn execute(&self) -> Result<u64> {
        crate::delivery::dispatch_due().await
    }
}
