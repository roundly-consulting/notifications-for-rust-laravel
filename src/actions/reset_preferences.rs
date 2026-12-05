//! Clears every channel override of a user.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Clears every channel override of a user.
#[derive(Debug, Clone, Copy, Default)]
pub struct ResetPreferences;

impl ResetPreferences {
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
    pub async fn execute(&self, user: &ModelRef) -> Result<()> {
        let owner = user.clone();
        crate::preferences::atomically(
            user,
            move || async move { crate::preferences::reset_locked(&owner).await },
        )
        .await
    }
}
