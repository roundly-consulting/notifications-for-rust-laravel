//! Marks every unread, unarchived item matching the filter read; the count marked.

use crate::error::Result;
use crate::inbox::InboxFilter;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Marks every unread, unarchived item matching the filter read; the count marked.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkAllInboxItemsRead;

impl MarkAllInboxItemsRead {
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
    pub async fn execute(&self, recipient: &ModelRef, filter: &InboxFilter) -> Result<u64> {
        crate::inbox::mark_all_read(&crate::host::require(recipient).await?, filter).await
    }
}
