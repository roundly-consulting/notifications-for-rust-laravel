//! The package's tables.

mod delivery;
mod digest_run;
mod inbox_item;
mod receipt;
mod reminder;

pub use delivery::{NotificationDelivery, NotificationDeliveryFactory};
pub use digest_run::{DigestRun, DigestRunFactory};
pub use inbox_item::{InboxItem, InboxItemFactory};
pub use receipt::{NotificationReceipt, NotificationReceiptFactory};
pub use reminder::{NotificationReminder, NotificationReminderFactory};

use serde_json::{Map, Value};

/// A JSON column read as an object (PHP's `array` cast: `[]` is an empty object).
pub(crate) fn object(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    }
}
