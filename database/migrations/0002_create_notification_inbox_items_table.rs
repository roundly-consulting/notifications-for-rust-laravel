//! The `notification_inbox_items` table: one row per collapsed inbox entry.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_inbox_items", |table| {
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
            table.string("category").length(100);
            table.string("priority").length(16);
            #[cfg(subject_keys = "bigint")]
            table.nullable_morphs("subject");
            #[cfg(subject_keys = "uuid")]
            table.nullable_uuid_morphs("subject");
            #[cfg(subject_keys = "ulid")]
            table.nullable_ulid_morphs("subject");
            #[cfg(context_keys = "bigint")]
            table.nullable_morphs("context");
            #[cfg(context_keys = "uuid")]
            table.nullable_uuid_morphs("context");
            #[cfg(context_keys = "ulid")]
            table.nullable_ulid_morphs("context");
            table.string("context_key").length(191).nullable();
            table.string("context_label").length(255).nullable();
            #[cfg(user_keys = "bigint")]
            table.nullable_morphs("actor");
            #[cfg(user_keys = "uuid")]
            table.nullable_uuid_morphs("actor");
            #[cfg(user_keys = "ulid")]
            table.nullable_ulid_morphs("actor");
            table.integer("count").unsigned().default("1");
            table.json("data");
            table.string("title").length(255);
            table.string("url").length(2048).nullable();
            table.string("open_key").length(64).nullable();
            table.unique("open_key").name("ninb_open_unique");
            table.date_time("collapse_until").nullable();
            #[cfg(primary_ids = "bigint")]
            table.foreign_id("reminder_id").nullable();
            #[cfg(primary_ids = "uuid")]
            table.uuid("reminder_id").nullable();
            #[cfg(primary_ids = "ulid")]
            table.ulid("reminder_id").nullable();
            table.date_time("first_event_at");
            table.date_time("last_event_at");
            table.date_time("read_at").nullable();
            table.date_time("archived_at").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table
                .index(["recipient_type", "recipient_id", "archived_at", "read_at", "last_event_at"])
                .name("ninb_list_idx");
            table.index(["recipient_type", "recipient_id", "context_key"]).name("ninb_context_idx");
            table.index(["reminder_id"]).name("ninb_reminder_idx");
            table
                .foreign(["reminder_id"])
                .references("notification_reminders", ["id"])
                .null_on_delete()
                .name("ninb_reminder_fk");
        })
        .await
}
