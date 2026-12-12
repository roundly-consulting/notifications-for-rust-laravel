//! Sends one claimed digest run.

use crate::error::Result;

/// Sends one claimed digest run.
#[derive(Debug, Clone, Copy, Default)]
pub struct SendDigest;

impl SendDigest {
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
    pub async fn execute(&self, run: crate::NotificationId) -> Result<()> {
        crate::digests::send(run).await
    }
}
