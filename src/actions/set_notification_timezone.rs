//! Sets (or clears) a user's notification timezone, and moves their deferred mail.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Sets (or clears) a user's notification timezone, and moves their deferred mail.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetNotificationTimezone;

impl SetNotificationTimezone {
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
    pub async fn execute(&self, user: &ModelRef, timezone: Option<&str>) -> Result<()> {
        let (host, timezone) = (crate::host::require(user).await?, timezone.map(str::to_owned));
        Box::pin(crate::preferences::atomically(user, move || async move {
            crate::preferences::set_timezone_locked(&host, timezone.as_deref()).await
        }))
        .await
    }
}
