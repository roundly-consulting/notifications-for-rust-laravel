//! Syncs the reminders of every subject of a type; the count of subjects.

use crate::error::Result;
use crate::host::HostModels;
use crate::types::TypeRegistry;

/// Syncs the reminders of every subject of a type; the count of subjects.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackfillReminders;

impl BackfillReminders {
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
    pub async fn execute(&self, kind: &str) -> Result<u64> {
        let definition = TypeRegistry::current().await.find(kind)?;
        let subjects = match definition.subject() {
            Some(morph) => HostModels::current().await.all(morph).await?,
            None => Vec::new(),
        };
        crate::remind::backfill(kind, subjects).await
    }
}
