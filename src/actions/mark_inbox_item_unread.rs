//! Marks one item unread.

use crate::error::Result;
use crate::models::InboxItem;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Marks one item unread.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkInboxItemUnread;

impl MarkInboxItemUnread {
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
        crate::inbox::mark_unread(recipient, item).await
    }
}
