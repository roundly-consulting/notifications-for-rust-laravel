//! Removes a subject's notifications for everyone (or one recipient): its items, its unsent mail and, for everyone, its pending reminders; the count removed.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Removes a subject's notifications for everyone (or one recipient): its items, its unsent mail and, for everyone, its pending reminders; the count removed.
#[derive(Debug, Clone, Copy, Default)]
pub struct RevokeNotifications;

impl RevokeNotifications {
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
    pub async fn execute(&self, subject: &ModelRef, recipient: Option<&ModelRef>) -> Result<u64> {
        crate::inbox::revoke(subject, recipient).await
    }
}
