//! Sets (or clears) a user's quiet hours, and moves their held mail.

use crate::error::Result;
use crate::time::QuietHours;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Sets (or clears) a user's quiet hours, and moves their held mail.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetQuietHours;

impl SetQuietHours {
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
    pub async fn execute(&self, user: &ModelRef, quiet: Option<&QuietHours>) -> Result<()> {
        let (host, quiet) = (crate::host::require(user).await?, quiet.cloned());
        Box::pin(crate::preferences::atomically(user, move || async move {
            crate::preferences::set_quiet_hours_locked(&host, quiet.as_ref()).await
        }))
        .await
    }
}
