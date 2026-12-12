//! The `notification_digest_runs` table: the ledger of digest mails, one per recipient and period.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_digest_runs", |table| {
            #[cfg(primary_ids = "bigint")]
            table.id();
            #[cfg(primary_ids = "uuid")]
            table.uuid("id").primary();
            #[cfg(primary_ids = "ulid")]
            table.ulid("id").primary();
            #[cfg(user_keys = "bigint")]
            table.morphs("recipient");
            #[cfg(user_keys = "uuid")]
            table.uuid_morphs("recipient");
            #[cfg(user_keys = "ulid")]
            table.ulid_morphs("recipient");
            table.string("frequency").length(16);
            table.string("period").length(16);
            table.string("status").length(16);
            table.integer("items_count").unsigned().default("0");
            table.integer("attempts").unsigned().default("0");
            table.date_time("claimed_at").nullable();
            table.date_time("sent_at").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table
                .unique(["recipient_type", "recipient_id", "frequency", "period"])
                .name("ndig_period_unique");
        })
        .await
}
