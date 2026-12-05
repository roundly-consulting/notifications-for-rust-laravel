//! The host fixtures: users (recipients, actors), tasks (subjects with an anchor and an owner),
//! teams (contexts and groups) and the options table the preferences live in.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name").nullable();
            table.string("email").nullable();
            table.string("locale").nullable();
            table.string("timezone").nullable();
            table.big_integer("team_id").nullable();
            table.string("role").nullable();
        })
        .await?;
    tx.schema()
        .create("tasks", |table| {
            table.id();
            table.string("title");
            table.big_integer("owner_id").nullable();
            table.date_time("due_at").nullable();
            table.string("starts_on").nullable();
            table.date_time("deleted_at").nullable();
        })
        .await?;
    tx.schema()
        .create("teams", |table| {
            table.id();
            table.string("name");
        })
        .await
}
