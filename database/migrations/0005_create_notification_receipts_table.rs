//! The `notification_receipts` table: idempotency receipts, one per key and recipient.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_receipts", |table| {
            table.id();
            table.string("key").length(64);
            table.morphs("recipient");
            table.date_time("created_at");
            table.unique(["key", "recipient_type", "recipient_id"]).name("nrec_unique");
            table.index(["created_at"]).name("nrec_created_idx");
        })
        .await
}
