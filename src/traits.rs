//! Host-model traits: a recipient's inbox and preferences (PHP `ReceivesNotifications`).

use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::error::Result;
use crate::handles::{ForSubject, InboxHandle, PreferencesHandle};
use crate::host::NotificationModel;
use crate::inbox::InboxFilter;

/// A model that receives notifications: its inbox and preferences.
///
/// ```ignore
/// impl ReceivesNotifications for User {}
///
/// let unread = user.unread_notification_count().await?;
/// user.notification_preferences().mute("tasks.assigned", None).await?;
/// ```
pub trait ReceivesNotifications: NotificationModel {
    /// The inbox of this model.
    fn inbox(&self) -> InboxHandle {
        InboxHandle::new(ModelRef::of(self))
    }

    /// The preferences of this model.
    fn notification_preferences(&self) -> PreferencesHandle {
        PreferencesHandle::new(ModelRef::of(self))
    }

    /// The count of unread, unarchived items.
    fn unread_notification_count(&self) -> impl Future<Output = Result<i64>> + Send {
        let reference = ModelRef::of(self);
        async move { crate::inbox::unread_count(&reference, &InboxFilter::default()).await }
    }
}

/// A model notifications are about: its sends, reminders and acknowledgements (PHP
/// `IsNotificationSubject` + `HasNotificationReminders`). Register it with
/// `NotificationsServiceProvider::subject::<M>()` (or `reminder_subject::<M>()`) for the
/// delete and save hooks.
pub trait NotificationSubject: NotificationModel {
    /// The handle of this subject.
    fn notifications(&self) -> ForSubject {
        ForSubject::new(ModelRef::of(self))
    }

    /// Re-syncs this subject's reminders; the count changed.
    fn sync_notification_reminders(&self) -> impl Future<Output = Result<u64>> + Send {
        let handle = self.notifications();
        async move { handle.sync(None).await }
    }
}
