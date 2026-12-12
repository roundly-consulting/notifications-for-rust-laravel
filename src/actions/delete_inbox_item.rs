//! Deletes one item (soft).

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Deletes one item (soft).
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteInboxItem;

impl DeleteInboxItem {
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
    pub async fn execute(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<()> {
        crate::inbox::delete(recipient, item).await
    }
}
