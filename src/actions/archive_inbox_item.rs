//! Archives one item (it stops collapsing).

use crate::error::Result;
use crate::models::InboxItem;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Archives one item (it stops collapsing).
#[derive(Debug, Clone, Copy, Default)]
pub struct ArchiveInboxItem;

impl ArchiveInboxItem {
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
    pub async fn execute(&self, recipient: &ModelRef, item: crate::NotificationId) -> Result<InboxItem> {
        crate::inbox::archive(recipient, item).await
    }
}
