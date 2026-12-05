//! Archives (`archive`) or deletes (`delete`) a deleted subject's items; the count.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Archives (`archive`) or deletes (`delete`) a deleted subject's items; the count.
#[derive(Debug, Clone, Copy, Default)]
pub struct ForgetSubjectInbox;

impl ForgetSubjectInbox {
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
    pub async fn execute(&self, subject: &ModelRef, mode: &str) -> Result<u64> {
        crate::inbox::forget_subject(subject, mode).await
    }
}
