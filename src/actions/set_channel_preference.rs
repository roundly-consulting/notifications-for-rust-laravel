//! Switches channels of one type on, off, or back to the default (`None`) for a user.

use crate::enums::Channel;
use crate::error::Result;
use crate::types::TypeRegistry;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Switches channels of one type on, off, or back to the default (`None`) for a user.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetChannelPreference;

impl SetChannelPreference {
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
        kind: &str,
        channels: &[Channel],
        enabled: Option<bool>,
    ) -> Result<()> {
        let types = TypeRegistry::current().await;
        let definition = types.find(kind)?;
        let (owner, channels) = (user.clone(), channels.to_vec());
        Box::pin(crate::preferences::atomically(user, move || async move {
            crate::preferences::set_channel_locked(&owner, definition.as_ref(), &channels, enabled, &types).await
        }))
        .await
    }
}
