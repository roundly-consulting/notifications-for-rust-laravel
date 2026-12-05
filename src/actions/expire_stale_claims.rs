//! Fails deliveries and digests whose worker died, and frees stuck reminders; the count.

use crate::error::Result;

/// Fails deliveries and digests whose worker died, and frees stuck reminders; the count.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExpireStaleClaims;

impl ExpireStaleClaims {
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
        crate::delivery::expire_stale_claims().await
    }
}
