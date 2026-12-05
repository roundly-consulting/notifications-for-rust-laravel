//! Switches channels of a whole category on, off, or back to the default for a user.

use crate::enums::Channel;
use crate::error::Result;
use crate::types::TypeRegistry;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Switches channels of a whole category on, off, or back to the default for a user.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetCategoryPreference;

impl SetCategoryPreference {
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
    pub async fn execute(
        &self,
        user: &ModelRef,
        category: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        let types = TypeRegistry::current().await;
        let (owner, category, channels) = (user.clone(), category.to_owned(), channels.to_vec());
        Box::pin(crate::preferences::atomically(user, move || async move {
            crate::preferences::set_category_locked(&owner, &category, &channels, enabled, &types).await
        }))
        .await
    }
}
