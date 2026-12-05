//! Writes a free-form inbox message to one recipient, outside the mail pipeline; `None` when the recipient can't see the subject or muted the inbox.

use crate::data::InboxMessage;
use crate::error::Result;
use crate::models::InboxItem;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Writes a free-form inbox message to one recipient, outside the mail pipeline; `None` when the recipient can't see the subject or muted the inbox (PHP `RecordInboxMessageAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RecordInboxMessage;

impl RecordInboxMessage {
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
    pub async fn execute(&self, recipient: &ModelRef, message: InboxMessage) -> Result<Option<InboxItem>> {
        Box::pin(crate::sending::inbox_message(recipient, message)).await
    }
}
