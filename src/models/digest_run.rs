//! The `notification_digest_runs` row: one digest mail per recipient, frequency and period.

use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::{DigestFrequency, DigestRunStatus};

/// The ledger entry of one digest mail.
#[model(table = "notification_digest_runs")]
pub struct DigestRun {
    /// The key.
    pub id: crate::NotificationId,
    /// The recipient's morph name.
    pub recipient_type: String,
    /// The recipient's key.
    pub recipient_id: crate::HostKey,
    /// The frequency.
    pub frequency: DigestFrequency,
    /// The period (`2026-03-28`, `2026-W14`, `off-…`).
    pub period: String,
    /// The state.
    pub status: DigestRunStatus,
    /// Items it listed.
    #[default]
    pub items_count: i64,
    /// Send attempts.
    #[default]
    pub attempts: i64,
    /// When a worker claimed it.
    pub claimed_at: Option<Timestamp>,
    /// When it was sent.
    pub sent_at: Option<Timestamp>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
}

impl DigestRun {
    /// The recipient.
    pub fn recipient(&self) -> ModelRef {
        ModelRef::new(self.recipient_type.clone(), self.recipient_id)
    }
}

/// The factory of [`DigestRun`] rows.
#[factory(DigestRun)]
pub struct DigestRunFactory;

impl DigestRunFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<DigestRun> {
        create!(DigestRun {
            recipient_type: "user",
            recipient_id: crate::key_types::placeholder::<crate::HostKey>(fake),
            frequency: DigestFrequency::Daily,
            period: "2026-01-01",
            status: DigestRunStatus::Pending,
        })
    }
}
