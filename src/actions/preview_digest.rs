//! The digest a user would get now, or `None` with nothing parked.

use crate::error::Result;
use crate::mail::NotificationMail;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// The digest a user would get now, or `None` with nothing parked.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreviewDigest;

impl PreviewDigest {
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
    pub async fn execute(&self, user: &ModelRef) -> Result<Option<NotificationMail>> {
        crate::digests::preview(&crate::host::require(user).await?).await
    }
}
