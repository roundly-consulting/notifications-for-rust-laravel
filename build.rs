//! Rebuilds when a migration changes, and names the four key axes the features pick (the PHP
//! twin's `key_type`, `subject_key_type`, `context_key_type` and `primary_key_type`) as
//! `user_keys`, `subject_keys`, `context_keys` and `primary_ids` cfgs: `bigint`, `uuid` or `ulid`.
//! Subjects and contexts follow the user key type unless their own feature says otherwise, as PHP's
//! blank `subject_key_type` / `context_key_type` follow `key_type`.

use std::env;

fn on(feature: &str) -> bool {
    env::var_os(format!("CARGO_FEATURE_{}", feature.to_uppercase().replace('-', "_"))).is_some()
}

/// The one type `features` (bigint, uuid, ulid) pick, or `None` when none is on.
fn picked(axis: &str, features: &[(&'static str, String)]) -> Option<&'static str> {
    let chosen: Vec<&'static str> = features
        .iter()
        .filter(|(_, feature)| on(feature))
        .map(|(kind, _)| *kind)
        .collect();
    assert!(
        chosen.len() <= 1,
        "the {axis} key type is picked by one feature: enable one of {}, not several",
        features
            .iter()
            .map(|(_, feature)| format!("`{feature}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    chosen.first().copied()
}

fn emit(name: &str, value: &str) {
    println!("cargo::rustc-check-cfg=cfg({name}, values(\"bigint\", \"uuid\", \"ulid\"))");
    println!("cargo::rustc-cfg={name}=\"{value}\"");
}

fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
    let user = picked(
        "user",
        &[("uuid", "uuid-keys".to_owned()), ("ulid", "ulid-keys".to_owned())],
    )
    .unwrap_or("bigint");
    let derived = |axis: &str| {
        picked(
            axis,
            &[
                ("bigint", format!("bigint-{axis}-keys")),
                ("uuid", format!("uuid-{axis}-keys")),
                ("ulid", format!("ulid-{axis}-keys")),
            ],
        )
        .unwrap_or(user)
    };
    emit("user_keys", user);
    emit("subject_keys", derived("subject"));
    emit("context_keys", derived("context"));
    emit(
        "primary_ids",
        picked(
            "primary",
            &[("uuid", "uuid-ids".to_owned()), ("ulid", "ulid-ids".to_owned())],
        )
        .unwrap_or("bigint"),
    );
}
