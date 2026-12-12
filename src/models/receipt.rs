//! The `notification_receipts` row: an idempotency receipt per key and recipient.

use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

/// A recipient was reached under an idempotency key: a replay sends nothing to it.
#[model(table = "notification_receipts")]
pub struct NotificationReceipt {
    /// The key.
    pub id: crate::NotificationId,
    /// The receipt digest.
    pub key: String,
    /// The recipient's morph name.
    pub recipient_type: String,
    /// The recipient's key.
    pub recipient_id: crate::HostKey,
    /// When it was written.
    pub created_at: Timestamp,
}

/// The factory of [`NotificationReceipt`] rows.
#[factory(NotificationReceipt)]
pub struct NotificationReceiptFactory;

impl NotificationReceiptFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<NotificationReceipt> {
        create!(NotificationReceipt {
            key: crate::keys::receipt(&fake.uuid().to_string()),
            recipient_type: "user",
            recipient_id: crate::key_types::placeholder::<crate::HostKey>(fake),
            created_at: crate::now(),
        })
    }
}
