//! Applies several preference changes at once, all or nothing.

use crate::error::Result;
use crate::preferences::PreferencesUpdate;
use crate::types::TypeRegistry;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Applies several preference changes at once, all or nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdatePreferences;

impl UpdatePreferences {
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
    pub async fn execute(&self, user: &ModelRef, update: &PreferencesUpdate) -> Result<()> {
        let types = TypeRegistry::current().await;
        Box::pin(crate::preferences::update(
            &crate::host::require(user).await?,
            update,
            &types,
        ))
        .await
    }
}
