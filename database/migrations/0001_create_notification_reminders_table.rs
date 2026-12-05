//! The `notification_reminders` table: scheduled reminders, escalations and repeating chains.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notification_reminders", |table| {
            table.id();
            table.string("kind").length(16);
            table.string("type").length(100);
            table.string("rule").length(100).nullable();
            table.morphs("subject");
            table.string("anchor").length(64).nullable();
            table.string("offset").length(32).nullable();
            table.date_time("anchor_value").nullable();
            table.date_time("due_at");
            table.small_integer("level").unsigned().default("0");
            table.foreign_id("parent_id").nullable();
            table.json("recipients").nullable();
            table.json("data").nullable();
            table.string("status").length(16);
            table.string("active_key").length(64).nullable();
            table.unique("active_key").name("nrem_active_unique");
            table.date_time("claimed_at").nullable();
            table.date_time("fired_at").nullable();
            table.date_time("acknowledged_at").nullable();
            table.nullable_morphs("acknowledger");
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
