//! Syncs the reminders of every subject of a type; the count of subjects.

use crate::error::Result;
use crate::host::{HostModels, PAGE, int_key};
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
        // Checks the type even when it has no subjects yet.
        let mut count = crate::remind::backfill(kind, Vec::new()).await?;
        let Some(morph) = definition.subject() else {
            return Ok(count);
        };
        // A page of subjects at a time, by key (PHP `chunkById(200)`).
        let models = HostModels::current().await;
        let mut after = None;
        loop {
            let page = models.page(morph, after, PAGE).await?;
            let Some(last) = page.last() else { break };
            after = int_key(&last.reference().id);
            let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= PAGE;
            count += crate::remind::backfill(kind, page).await?;
            if !full || after.is_none() {
                break;
            }
        }
        Ok(count)
    }
}
