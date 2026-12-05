//! Redeems a one-click unsubscribe token: switches the type's mail off for its recipient.

use crate::error::Result;
use crate::mail::UnsubscribeResult;

/// Redeems a one-click unsubscribe token: switches the type's mail off for its recipient.
#[derive(Debug, Clone, Copy, Default)]
pub struct RedeemUnsubscribe;

impl RedeemUnsubscribe {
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
    pub async fn execute(&self, token: &str) -> Result<UnsubscribeResult> {
        Box::pin(crate::mail::redeem(token)).await
    }
}
