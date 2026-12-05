//! Acknowledges a subject's reminders (of a type, by one recipient): stops their escalations and chains; the count cancelled.

use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Acknowledges a subject's reminders (of a type, by one recipient): stops their escalations and chains; the count cancelled.
#[derive(Debug, Clone, Copy, Default)]
pub struct Acknowledge;

impl Acknowledge {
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
    pub async fn execute(&self, subject: &ModelRef, kind: Option<&str>, by: Option<&ModelRef>) -> Result<u64> {
        crate::remind::acknowledge(subject, kind, by).await
    }
}
