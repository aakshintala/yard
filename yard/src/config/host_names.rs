//! The names people see for hosts: `[hosts.<key>] display_name`, in place of
//! the key (contracts.md, Config). Stored keys, commands and conditions keep
//! the key; only text a person reads takes the name. Edit for how a host is
//! named to people, not for which host does what.

use std::collections::BTreeMap;
use std::sync::RwLock;

/// Kept process-wide because text about a host is written where no config is
/// in hand (the store's posts, a refusal's `Display`).
static NAMES: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// Take the names of `new`, the config now in force, in place of `old`'s: a
/// host `new` no longer has loses its name. Only for a config that is in
/// force: one that is merely parsed, as a refused reload's is, names nothing.
pub(crate) fn publish(
    old: Option<&BTreeMap<String, super::Host>>,
    new: &BTreeMap<String, super::Host>,
) {
    let mut names = NAMES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for key in old.into_iter().flat_map(BTreeMap::keys) {
        if !new.contains_key(key) {
            names.remove(key);
        }
    }
    for (key, host) in new {
        match &host.display_name {
            Some(name) => names.insert(key.clone(), name.clone()),
            None => names.remove(key),
        };
    }
}

/// Name `key` for a test of text written where no config is in hand.
#[cfg(test)]
pub(crate) fn name_for_test(key: &str, name: &str) {
    NAMES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key.to_string(), name.to_string());
}

/// A `host:<key>[:<limit>]` condition name with the host as people see it;
/// any other name as it is.
pub(crate) fn shown_condition(name: &str) -> String {
    let Some(rest) = name.strip_prefix("host:") else {
        return name.to_string();
    };
    match rest.split_once(':') {
        Some((key, limit)) => format!("host:{}:{limit}", shown_host(key)),
        None => format!("host:{}", shown_host(rest)),
    }
}

/// What people see for the host `key`: its display name, else the key.
pub(crate) fn shown_host(key: &str) -> String {
    let names = NAMES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    names.get(key).map_or_else(|| key.to_string(), Clone::clone)
}
