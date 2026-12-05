//! Cancels a subject's pending reminders (of a type, for one recipient); the count.

use crate::enums::CancelReason;
use crate::error::Result;
use package_toolkit_for_rust_laravel::reference::ModelRef;

/// Cancels a subject's pending reminders (of a type, for one recipient); the count.
#[derive(Debug, Clone, Copy, Default)]
pub struct CancelReminders;

impl CancelReminders {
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
    pub async fn execute(
        &self,
        subject: &ModelRef,
        kind: Option<&str>,
        reason: CancelReason,
        recipient: Option<&ModelRef>,
    ) -> Result<u64> {
        let (subject, kind, recipient) = (subject.clone(), kind.map(str::to_owned), recipient.cloned());
        laravel::db::transaction(async move |_| {
            crate::remind::cancel_pending(&subject, kind.as_deref(), reason, recipient.as_ref())
                .await
                .map_err(laravel::Error::from)
        })
        .await
        .map_err(crate::error::NotificationsError::from)
    }
}
