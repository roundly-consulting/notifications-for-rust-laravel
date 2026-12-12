//! Sends one mail delivery (the queued job's work).

use crate::error::Result;
use crate::host::HostModels;
use crate::types::TypeRegistry;

/// Sends one mail delivery (the queued job's work).
#[derive(Debug, Clone, Copy, Default)]
pub struct DeliverMail;

impl DeliverMail {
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
    pub async fn execute(&self, delivery: crate::NotificationId) -> Result<()> {
        crate::delivery::deliver(delivery, &TypeRegistry::current().await, &HostModels::current().await).await
    }
}
