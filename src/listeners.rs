//! The subject lifecycle (PHP `SubjectLifecycle`): a deleted subject cancels its reminders and
//! archives or deletes its items; a created, restored or re-anchored one re-syncs its reminders.
//! Model events run after the commit, like PHP's `afterCommit`.

use laravel::event::Event;
use laravel::model::{Created, Deleted, Updated};
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::ReminderStatus;
use crate::host::NotificationModel;
use crate::models::NotificationReminder;
use crate::types::TypeRegistry;

async fn sync(subject: ModelRef) {
    let result = async {
        let api = crate::notifications().await?;
        api.sync_reminders(&subject, None).await.map_err(laravel::Error::from)
    }
    .await;
    // A lost race is absorbed: the fire step re-reads the anchor anyway.
    if let Err(error) = result {
        laravel::report(error);
    }
}

/// A created subject schedules its types' reminders.
pub(crate) async fn created<M: NotificationModel>(event: Event<Created<M>>) -> laravel::Result<()> {
    let subject = ModelRef::of(&event.model);
    if TypeRegistry::current().await.for_subject(&subject.kind).is_empty() {
        return Ok(());
    }
    sync(subject).await;
    Ok(())
}

/// An updated subject re-syncs when an anchor changed (or it was restored).
pub(crate) async fn updated<M: NotificationModel>(event: Event<Updated<M>>) -> laravel::Result<()> {
    let subject = ModelRef::of(&event.model);
    let types = TypeRegistry::current().await.for_subject(&subject.kind);
    let changed: Vec<&'static str> = event.changes.columns().collect();
    let restored = changed.contains(&"deleted_at")
        && serde_json::to_value(&event.model)
            .ok()
            .and_then(|value| value.get("deleted_at").cloned())
            .is_some_and(|value| value.is_null());
    if restored {
        if !types.is_empty() {
            sync(subject).await;
        }
        return Ok(());
    }
    let mut anchored = types.iter().any(|kind| {
        kind.reminders().iter().any(|rule| {
            rule.attribute()
                .or_else(|| rule.anchor_attribute())
                .is_some_and(|attribute| changed.contains(&attribute))
        })
    });
    if !anchored {
        let ad_hoc: Vec<Option<String>> = crate::remind::for_subject(&subject, None)
            .filter(NotificationReminder::status.eq(ReminderStatus::Pending))
            .filter(NotificationReminder::anchor.is_not_null())
            .pluck(NotificationReminder::anchor)
            .await?;
        anchored = ad_hoc
            .iter()
            .flatten()
            .any(|attribute| changed.contains(&attribute.as_str()));
    }
    if anchored {
        sync(subject).await;
    }
    Ok(())
}

/// A deleted subject cancels its reminders and forgets its items (`NOTIFICATIONS_INBOX_ON_SUBJECT_DELETED`).
pub(crate) async fn deleted<M: NotificationModel>(event: Event<Deleted<M>>) -> laravel::Result<()> {
    let subject = ModelRef::of(&event.model);
    crate::notifications().await?.subject_deleted(&subject).await?;
    Ok(())
}
