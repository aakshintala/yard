//! Passive process-wide host display names used by value formatting.
//! Config owns publication; stored keys and routing are never changed here.

use std::collections::BTreeMap;
use std::sync::RwLock;

static NAMES: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// Publish explicit key/name updates; None removes a display name.
pub fn publish(updates: impl IntoIterator<Item = (String, Option<String>)>) {
    let mut names = NAMES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (key, name) in updates {
        match name {
            Some(name) => names.insert(key, name),
            None => names.remove(&key),
        };
    }
}

/// The host's display name, or its key when none is published.
pub fn shown_host(key: &str) -> String {
    let names = NAMES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    names.get(key).map_or_else(|| key.to_string(), Clone::clone)
}
