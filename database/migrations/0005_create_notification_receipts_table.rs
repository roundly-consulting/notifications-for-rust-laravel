//! The `notification_receipts` table: idempotency receipts, one per key and recipient.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_receipts", |table| {
            #[cfg(primary_ids = "bigint")]
            table.id();
            #[cfg(primary_ids = "uuid")]
            table.uuid("id").primary();
            #[cfg(primary_ids = "ulid")]
            table.ulid("id").primary();
            table.string("key").length(64);
            #[cfg(user_keys = "bigint")]
            table.morphs("recipient");
            #[cfg(user_keys = "uuid")]
            table.uuid_morphs("recipient");
            #[cfg(user_keys = "ulid")]
            table.ulid_morphs("recipient");
            table.date_time("created_at");
            table.unique(["key", "recipient_type", "recipient_id"]).name("nrec_unique");
            table.index(["created_at"]).name("nrec_created_idx");
        })
        .await
}
