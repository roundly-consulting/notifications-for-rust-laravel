//! The host fixtures: users (recipients, actors), tasks (subjects with an anchor and an owner),
//! teams (contexts and groups) and the options table the preferences live in.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            #[cfg(user_keys = "bigint")]
            table.id();
            #[cfg(user_keys = "uuid")]
            table.uuid("id").primary();
            #[cfg(user_keys = "ulid")]
            table.ulid("id").primary();
            table.string("name").nullable();
            table.string("email").nullable();
            table.string("locale").nullable();
            table.string("timezone").nullable();
            #[cfg(context_keys = "bigint")]
            table.big_integer("team_id").nullable();
            #[cfg(context_keys = "uuid")]
            table.uuid("team_id").nullable();
            #[cfg(context_keys = "ulid")]
            table.ulid("team_id").nullable();
            table.string("role").nullable();
            table.date_time("deleted_at").nullable();
        })
        .await?;
    tx.schema()
        .create("tasks", |table| {
            #[cfg(subject_keys = "bigint")]
            table.id();
            #[cfg(subject_keys = "uuid")]
            table.uuid("id").primary();
            #[cfg(subject_keys = "ulid")]
            table.ulid("id").primary();
            table.string("title");
            #[cfg(user_keys = "bigint")]
            table.big_integer("owner_id").nullable();
            #[cfg(user_keys = "uuid")]
            table.uuid("owner_id").nullable();
            #[cfg(user_keys = "ulid")]
            table.ulid("owner_id").nullable();
            table.date_time("due_at").nullable();
            table.string("starts_on").nullable();
            table.date_time("deleted_at").nullable();
        })
        .await?;
    tx.schema()
        .create("teams", |table| {
            #[cfg(context_keys = "bigint")]
            table.id();
            #[cfg(context_keys = "uuid")]
            table.uuid("id").primary();
            #[cfg(context_keys = "ulid")]
            table.ulid("id").primary();
            table.string("name");
        })
        .await
}
