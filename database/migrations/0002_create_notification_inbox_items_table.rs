//! The `notification_inbox_items` table: one row per collapsed inbox entry.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_inbox_items", |table| {
            table.id();
            table.morphs("recipient");
            table.string("type").length(100);
            table.string("category").length(100);
            table.string("priority").length(16);
            table.nullable_morphs("subject");
            table.nullable_morphs("context");
            table.string("context_key").length(191).nullable();
            table.string("context_label").length(255).nullable();
            table.nullable_morphs("actor");
            table.integer("count").unsigned().default("1");
            table.json("data");
            table.string("title").length(255);
            table.string("url").length(2048).nullable();
            table.string("open_key").length(64).nullable();
            table.unique("open_key").name("ninb_open_unique");
            table.date_time("collapse_until").nullable();
            table.foreign_id("reminder_id").nullable();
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
