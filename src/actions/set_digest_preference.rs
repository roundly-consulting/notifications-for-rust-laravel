//! Sets a user's digest frequency and time, and moves their parked mail.

use crate::error::Result;
use crate::preferences::DigestPreferenceData;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Sets a user's digest frequency and time, and moves their parked mail.
#[derive(Debug, Clone, Copy, Default)]
pub struct SetDigestPreference;

impl SetDigestPreference {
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
    pub async fn execute(&self, user: &ModelRef, preference: &DigestPreferenceData) -> Result<()> {
        let (host, preference) = (crate::host::require(user).await?, preference.clone());
        Box::pin(crate::preferences::atomically(user, move || async move {
            crate::preferences::set_digest_locked(&host, &preference).await
        }))
        .await
    }
}
