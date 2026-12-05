//! Runs the scheduled sweep: stale claims, due deliveries, digests, reminders and escalations (all, or `only` those parts).

use crate::data::SweepReport;
use crate::error::Result;

/// Runs the scheduled sweep: stale claims, due deliveries, digests, reminders and escalations (all, or `only` those parts).
#[derive(Debug, Clone, Copy, Default)]
pub struct Sweep;

impl Sweep {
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
    pub async fn execute(&self, only: Option<&[String]>) -> Result<SweepReport> {
        Box::pin(crate::maintenance::sweep(only)).await
    }
}
