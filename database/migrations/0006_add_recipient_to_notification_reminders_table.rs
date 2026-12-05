//! The recipient a repeating reminder chain belongs to (one chain per recipient).

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("notification_reminders", |table| {
            table.nullable_morphs("recipient");
        })
        .await
}
