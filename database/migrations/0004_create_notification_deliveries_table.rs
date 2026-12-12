//! The `notification_deliveries` table: one row per pending, held, parked or sent mail.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_deliveries", |table| {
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
            table.string("type").length(100);
            table.string("channel").length(16).default("mail");
            #[cfg(subject_keys = "bigint")]
            table.nullable_morphs("subject");
            #[cfg(subject_keys = "uuid")]
            table.nullable_uuid_morphs("subject");
            #[cfg(subject_keys = "ulid")]
            table.nullable_ulid_morphs("subject");
            #[cfg(primary_ids = "bigint")]
            table.foreign_id("inbox_item_id").nullable();
            #[cfg(primary_ids = "uuid")]
            table.uuid("inbox_item_id").nullable();
            #[cfg(primary_ids = "ulid")]
            table.ulid("inbox_item_id").nullable();
            #[cfg(primary_ids = "bigint")]
            table.foreign_id("digest_run_id").nullable();
            #[cfg(primary_ids = "uuid")]
            table.uuid("digest_run_id").nullable();
            #[cfg(primary_ids = "ulid")]
            table.ulid("digest_run_id").nullable();
            table.string("digest_frequency").length(16).nullable();
            table.string("digest_period").length(16).nullable();
            table.string("status").length(16);
            table.string("open_key").length(64).nullable();
            table.unique("open_key").name("ndel_open_unique");
            table.date_time("window_ends_at").nullable();
            table.date_time("send_after").nullable();
            table.integer("events_count").unsigned().default("1");
            table.date_time("first_event_at");
            table.date_time("last_event_at");
            #[cfg(user_keys = "bigint")]
            table.nullable_morphs("actor");
            #[cfg(user_keys = "uuid")]
            table.nullable_uuid_morphs("actor");
            #[cfg(user_keys = "ulid")]
            table.nullable_ulid_morphs("actor");
            table.string("context_key").length(191).nullable();
            table.string("context_label").length(255).nullable();
            table.json("data");
            table.long_text("payload").nullable();
            table.uuid("notification_id").nullable();
            table.string("source").length(16).default("type");
            table.integer("attempts").unsigned().default("0");
            table.date_time("claimed_at").nullable();
            table.date_time("sent_at").nullable();
            table.string("cancel_reason").length(32).nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table.index(["status", "send_after"]).name("ndel_due_idx");
            table.index(["recipient_type", "recipient_id", "status"]).name("ndel_recipient_idx");
            table.index(["notification_id"]).name("ndel_notification_idx");
            table.index(["inbox_item_id"]).name("ndel_item_idx");
            table.index(["digest_run_id"]).name("ndel_run_idx");
            table
                .foreign(["inbox_item_id"])
                .references("notification_inbox_items", ["id"])
                .null_on_delete()
                .name("ndel_item_fk");
            table
                .foreign(["digest_run_id"])
                .references("notification_digest_runs", ["id"])
                .null_on_delete()
                .name("ndel_run_fk");
        })
        .await
}
