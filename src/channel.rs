//! The `inbox` notification channel (PHP `InboxChannel`): a host's own `#[notification]` writes
//! an entry of a package type to the recipient's inbox.
//!
//! ```ignore
//! impl Receives<Inbox> for User {
//!     fn route(&self) -> Option<ModelRef> {
//!         Some(ModelRef::of(self))
//!     }
//! }
//!
//! #[notification]
//! impl InvoicePaid {
//!     #[via(Inbox)]
//!     fn inbox(&self, _user: &User) -> InboxMessage {
//!         InboxMessage::new("billing.invoice_paid").with(self.data())
//!     }
//! }
//! ```

use laravel::notification;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::data::InboxMessage;

/// The inbox channel: the route is the recipient's reference, the message an [`InboxMessage`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Inbox;

#[notification::channel(name = "inbox")]
impl Inbox {
    async fn send(recipient: ModelRef, message: InboxMessage) -> laravel::Result<()> {
        crate::notifications().await?.inbox_message(&recipient, message).await?;
        Ok(())
    }
}
