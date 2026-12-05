//! Until when a snoozed repeating chain stays quiet.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("notification_reminders", |table| {
            table.date_time("snoozed_until").nullable();
        })
        .await
}
