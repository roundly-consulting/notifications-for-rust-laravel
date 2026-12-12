//! The `notification_reminders` table: scheduled reminders, escalations and repeating chains.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_reminders", |table| {
            #[cfg(primary_ids = "bigint")]
            table.id();
            #[cfg(primary_ids = "uuid")]
            table.uuid("id").primary();
            #[cfg(primary_ids = "ulid")]
            table.ulid("id").primary();
            table.string("kind").length(16);
            table.string("type").length(100);
            table.string("rule").length(100).nullable();
            #[cfg(subject_keys = "bigint")]
            table.morphs("subject");
            #[cfg(subject_keys = "uuid")]
            table.uuid_morphs("subject");
            #[cfg(subject_keys = "ulid")]
            table.ulid_morphs("subject");
            table.string("anchor").length(64).nullable();
            table.string("offset").length(32).nullable();
            table.date_time("anchor_value").nullable();
            table.date_time("due_at");
            table.small_integer("level").unsigned().default("0");
            #[cfg(primary_ids = "bigint")]
            table.foreign_id("parent_id").nullable();
            #[cfg(primary_ids = "uuid")]
            table.uuid("parent_id").nullable();
            #[cfg(primary_ids = "ulid")]
            table.ulid("parent_id").nullable();
            table.json("recipients").nullable();
            table.json("data").nullable();
            table.string("status").length(16);
            table.string("active_key").length(64).nullable();
            table.unique("active_key").name("nrem_active_unique");
            table.date_time("claimed_at").nullable();
            table.date_time("fired_at").nullable();
            table.date_time("acknowledged_at").nullable();
            #[cfg(user_keys = "bigint")]
            table.nullable_morphs("acknowledger");
            #[cfg(user_keys = "uuid")]
            table.nullable_uuid_morphs("acknowledger");
            #[cfg(user_keys = "ulid")]
            table.nullable_ulid_morphs("acknowledger");
            table.string("cancel_reason").length(32).nullable();
            table.integer("attempts").unsigned().default("0");
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table.index(["status", "due_at"]).name("nrem_due_idx");
            table.index(["subject_type", "subject_id", "type"]).name("nrem_subject_idx");
            table.index(["parent_id"]).name("nrem_parent_idx");
            table
                .foreign(["parent_id"])
                .references("notification_reminders", ["id"])
                .null_on_delete()
                .name("nrem_parent_fk");
        })
        .await
}
