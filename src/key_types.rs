//! The four key axes (the PHP twin's `notifications.key_type`, `subject_key_type`,
//! `context_key_type` and `primary_key_type`), each chosen at build time because a model's field
//! types can't follow runtime config. `build.rs` turns the features into the `user_keys`,
//! `subject_keys`, `context_keys` and `primary_ids` cfgs.

use package_toolkit_for_rust_laravel::reference::RefKey;

/// The key of a user (a recipient, an actor or an acknowledger) as the `recipient_id`, `actor_id`
/// and `acknowledger_id` columns store it: an integer, or a UUID / ULID with the `uuid-keys` /
/// `ulid-keys` feature (`NOTIFICATIONS_KEY_TYPE`).
#[cfg(user_keys = "bigint")]
pub type HostKey = i64;
/// The key of a user (the `uuid-keys` feature).
#[cfg(user_keys = "uuid")]
pub type HostKey = laravel::str::Uuid;
/// The key of a user (the `ulid-keys` feature), bound and stored lower case as PHP's `HasUlids`
/// writes it.
#[cfg(user_keys = "ulid")]
pub type HostKey = package_toolkit_for_rust_laravel::ulid::LowerUlid;

/// The key of a subject as the `subject_id` columns store it: the user key type, unless a
/// `bigint-subject-keys` / `uuid-subject-keys` / `ulid-subject-keys` feature picks another
/// (`NOTIFICATIONS_SUBJECT_KEY_TYPE`).
#[cfg(subject_keys = "bigint")]
pub type SubjectKey = i64;
/// The key of a subject (UUID).
#[cfg(subject_keys = "uuid")]
pub type SubjectKey = laravel::str::Uuid;
/// The key of a subject (ULID, lower case).
#[cfg(subject_keys = "ulid")]
pub type SubjectKey = package_toolkit_for_rust_laravel::ulid::LowerUlid;

/// The key of a context model as the `context_id` column stores it: the user key type, unless a
/// `bigint-context-keys` / `uuid-context-keys` / `ulid-context-keys` feature picks another
/// (`NOTIFICATIONS_CONTEXT_KEY_TYPE`).
#[cfg(context_keys = "bigint")]
pub type ContextKey = i64;
/// The key of a context model (UUID).
#[cfg(context_keys = "uuid")]
pub type ContextKey = laravel::str::Uuid;
/// The key of a context model (ULID, lower case).
#[cfg(context_keys = "ulid")]
pub type ContextKey = package_toolkit_for_rust_laravel::ulid::LowerUlid;

/// The package tables' own key: an auto-incrementing integer, or a version 7 UUID / ULID with the
/// `uuid-ids` / `ulid-ids` feature (`NOTIFICATIONS_PRIMARY_KEY_TYPE`). Both string keys are
/// time-ordered, so ordering by key stays oldest first.
#[cfg(primary_ids = "bigint")]
pub type NotificationId = i64;
/// The package tables' own key (the `uuid-ids` feature).
#[cfg(primary_ids = "uuid")]
pub type NotificationId = laravel::str::Uuid;
/// The package tables' own key (the `ulid-ids` feature), bound and stored lower case as PHP's
/// `HasUlids` writes it.
#[cfg(primary_ids = "ulid")]
pub type NotificationId = package_toolkit_for_rust_laravel::ulid::LowerUlid;

const fn named(uuid: bool, by_ulid: bool) -> &'static str {
    if uuid {
        "uuid"
    } else if by_ulid {
        "ulid"
    } else {
        "bigint"
    }
}

/// The user key type this build stores: what `NOTIFICATIONS_KEY_TYPE` must say.
#[must_use]
pub const fn host_key_type() -> &'static str {
    named(cfg!(user_keys = "uuid"), cfg!(user_keys = "ulid"))
}

/// The subject key type this build stores: what `NOTIFICATIONS_SUBJECT_KEY_TYPE` must say (blank
/// = the user key type).
#[must_use]
pub const fn subject_key_type() -> &'static str {
    named(cfg!(subject_keys = "uuid"), cfg!(subject_keys = "ulid"))
}

/// The context key type this build stores: what `NOTIFICATIONS_CONTEXT_KEY_TYPE` must say (blank
/// = the user key type).
#[must_use]
pub const fn context_key_type() -> &'static str {
    named(cfg!(context_keys = "uuid"), cfg!(context_keys = "ulid"))
}

/// The package tables' key type this build stores: what `NOTIFICATIONS_PRIMARY_KEY_TYPE` must say.
#[must_use]
pub const fn primary_key_type() -> &'static str {
    named(cfg!(primary_ids = "uuid"), cfg!(primary_ids = "ulid"))
}

/// A fresh key for a package row written without its model (a version 7 UUID or a ULID).
#[cfg(not(primary_ids = "bigint"))]
pub(crate) fn new_id() -> NotificationId {
    #[cfg(primary_ids = "uuid")]
    {
        laravel::str::uuid7()
    }
    #[cfg(primary_ids = "ulid")]
    {
        NotificationId::generate()
    }
}

/// A key type the package reads host keys of: `i64`, `Uuid` or the toolkit's `LowerUlid`, each
/// only in its canonical spelling (an integer as `5` or `"5"`, never `"05"`, `"+5"` or `" 5"`; a
/// UUID or ULID in lowercase, what PHP stores), so one row never answers to many spellings.
pub trait HostModelKey: laravel::model::ModelKey + Copy + Into<RefKey> {
    /// `key` as this type, when it spells one canonically.
    fn from_ref(key: &RefKey) -> Option<Self>;

    /// A key no row holds (`0`, the nil UUID or ULID), so a filter on a key that doesn't parse
    /// matches nothing.
    #[doc(hidden)]
    fn unmatched() -> Self;

    /// A key for a factory row: `1`, or a fresh UUID / ULID.
    #[doc(hidden)]
    fn placeholder(fake: &mut laravel::model::Faker) -> Self;
}

impl HostModelKey for i64 {
    fn from_ref(key: &RefKey) -> Option<Self> {
        key.as_int()
    }

    fn unmatched() -> Self {
        0
    }

    fn placeholder(_fake: &mut laravel::model::Faker) -> Self {
        1
    }
}

fn canonical<T: std::str::FromStr + std::fmt::Display>(key: &RefKey) -> Option<T> {
    let RefKey::String(text) = key else {
        return None;
    };
    let parsed: T = text.parse().ok()?;
    (parsed.to_string() == *text).then_some(parsed)
}

impl HostModelKey for laravel::str::Uuid {
    fn from_ref(key: &RefKey) -> Option<Self> {
        canonical(key)
    }

    fn unmatched() -> Self {
        Self::nil()
    }

    fn placeholder(fake: &mut laravel::model::Faker) -> Self {
        fake.uuid()
    }
}

impl HostModelKey for package_toolkit_for_rust_laravel::ulid::LowerUlid {
    fn from_ref(key: &RefKey) -> Option<Self> {
        canonical(key)
    }

    fn unmatched() -> Self {
        laravel::str::Ulid::from(0_u128).into()
    }

    fn placeholder(fake: &mut laravel::model::Faker) -> Self {
        fake.ulid().into()
    }
}

/// A factory key of type `K` (the user key type unless named).
pub(crate) fn placeholder<K: HostModelKey>(fake: &mut laravel::model::Faker) -> K {
    K::placeholder(fake)
}

/// A user key (recipient, actor, acknowledger) as this build stores it.
#[must_use]
pub(crate) fn user_key(key: &RefKey) -> Option<HostKey> {
    HostKey::from_ref(key)
}

/// A subject key as this build stores it.
#[must_use]
pub(crate) fn subject_key(key: &RefKey) -> Option<SubjectKey> {
    SubjectKey::from_ref(key)
}

/// A package row key from text (a route segment, a payload), when it spells one canonically.
#[must_use]
pub(crate) fn notification_id(text: &str) -> Option<NotificationId> {
    NotificationId::from_ref(&RefKey::String(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_are_read_only_in_their_canonical_spelling() {
        assert_eq!(i64::from_ref(&RefKey::Int(7)), Some(7));
        assert_eq!(i64::from_ref(&RefKey::String("7".into())), Some(7));
        for spelling in ["05", "+5", " 5", "-5", "abc", "9223372036854775808"] {
            assert_eq!(i64::from_ref(&RefKey::String(spelling.into())), None, "{spelling}");
        }
    }

    #[test]
    fn uuids_and_ulids_are_read_only_in_their_stored_case() {
        type LowerUlid = package_toolkit_for_rust_laravel::ulid::LowerUlid;
        let lower = "0193b6a2-6f1e-7c3a-9d2b-4c5e6f708192";
        let read = laravel::str::Uuid::from_ref(&RefKey::String(lower.into()));
        assert_eq!(read.map(|id| id.to_string()).as_deref(), Some(lower));
        assert_eq!(
            laravel::str::Uuid::from_ref(&RefKey::String(lower.to_uppercase())),
            None
        );
        assert_eq!(laravel::str::Uuid::from_ref(&RefKey::Int(5)), None);
        let lower = "01hzy3m5q8v2n4k6r9t0w1x2y3";
        let read = LowerUlid::from_ref(&RefKey::String(lower.into()));
        assert_eq!(read.map(|id| id.to_string()).as_deref(), Some(lower));
        assert_eq!(LowerUlid::from_ref(&RefKey::String(lower.to_uppercase())), None);
    }

    #[test]
    fn the_build_names_its_key_types() {
        for named in [
            host_key_type(),
            subject_key_type(),
            context_key_type(),
            primary_key_type(),
        ] {
            assert!(matches!(named, "bigint" | "uuid" | "ulid"), "{named}");
        }
        assert_eq!(user_key(&RefKey::Int(5)).is_some(), host_key_type() == "bigint");
        assert_eq!(subject_key(&RefKey::Int(5)).is_some(), subject_key_type() == "bigint");
        assert_eq!(
            ContextKey::from_ref(&RefKey::Int(5)).is_some(),
            context_key_type() == "bigint"
        );
        assert_eq!(notification_id("5").is_some(), primary_key_type() == "bigint");
    }
}
