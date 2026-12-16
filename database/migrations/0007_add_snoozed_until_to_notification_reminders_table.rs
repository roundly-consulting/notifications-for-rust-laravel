//! Until when a snoozed repeating chain stays quiet.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("notification_reminders", |table| {
            table.date_time("snoozed_until").nullable();
        })
        .await
}
