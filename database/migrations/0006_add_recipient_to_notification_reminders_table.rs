//! The recipient a repeating reminder chain belongs to (one chain per recipient).

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("notification_reminders", |table| {
            #[cfg(user_keys = "bigint")]
            table.nullable_morphs("recipient");
            #[cfg(user_keys = "uuid")]
            table.nullable_uuid_morphs("recipient");
            #[cfg(user_keys = "ulid")]
            table.nullable_ulid_morphs("recipient");
        })
        .await
}
