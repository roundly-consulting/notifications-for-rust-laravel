//! The keys rows are found by: SHA-256 digests over `|`-joined parts, byte for byte the PHP
//! twin's `Support\Keys` (pinned by `keys.json`).

use crypto_for_rust_laravel::hash::{Digest, HashAlgorithm};

/// The lane of ordinary sends; escalation level `n` collapses in its own lane `esc:n`.
pub const ORDINARY_LANE: &str = "-";

/// The lane of an escalation level.
#[must_use]
pub fn lane(escalation_level: i64) -> String {
    if escalation_level > 0 {
        format!("esc:{escalation_level}")
    } else {
        ORDINARY_LANE.to_owned()
    }
}

/// The SHA-256 hex digest of `value`.
#[must_use]
pub fn digest(value: &str) -> String {
    Digest::new(HashAlgorithm::Sha256).hex(value)
}

/// The inbox item a send collapses into.
#[must_use]
pub fn collapse(recipient: &str, kind: &str, subject: Option<&str>, context_key: Option<&str>, lane: &str) -> String {
    digest(
        &[
            "inbox",
            recipient,
            kind,
            subject.unwrap_or("-"),
            context_key.unwrap_or("-"),
            lane,
        ]
        .join("|"),
    )
}

/// The open mail delivery a send folds into.
#[must_use]
pub fn dedupe(recipient: &str, kind: &str, subject: Option<&str>, context_key: Option<&str>, lane: &str) -> String {
    digest(
        &[
            "inbox",
            recipient,
            kind,
            subject.unwrap_or("-"),
            context_key.unwrap_or("-"),
            lane,
            "mail",
        ]
        .join("|"),
    )
}

/// An idempotency receipt.
#[must_use]
pub fn receipt(idempotency_key: &str) -> String {
    digest(&format!("receipt|{idempotency_key}"))
}

/// A pending reminder's active key.
#[must_use]
pub fn reminder(subject: &str, kind: &str, rule: &str, offset: Option<&str>) -> String {
    digest(&["reminder", subject, kind, rule, offset.unwrap_or("-")].join("|"))
}

/// An escalation level's active key.
#[must_use]
pub fn escalation(parent: &str, level: i64) -> String {
    digest(&["escalation", parent, &level.to_string()].join("|"))
}
