//! Sends a notification to its recipients: validates, resolves, fans out above the threshold, and arms send escalations.

use crate::data::{self, SendResult};
use crate::error::Result;

/// Sends a notification to its recipients: validates, resolves, fans out above the threshold, and arms send escalations (PHP `SendNotificationAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SendNotification;

impl SendNotification {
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
    pub async fn execute(&self, input: data::SendNotification) -> Result<SendResult> {
        Box::pin(crate::sending::send(input)).await
    }
}
