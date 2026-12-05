//! Starts the digest runs that are due; the count started.

use crate::error::Result;

/// Starts the digest runs that are due; the count started.
#[derive(Debug, Clone, Copy, Default)]
pub struct SendDueDigests;

impl SendDueDigests {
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
        crate::digests::send_due().await
    }
}
