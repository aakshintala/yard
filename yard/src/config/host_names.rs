//! The names people see for hosts: `[hosts.<key>] display_name`, in place of
//! the key (contracts.md, Config). Stored keys, commands and conditions keep
//! the key; only text a person reads takes the name. Edit for how a host is
//! named to people, not for which host does what.

pub(crate) use crate::values::host_names::shown_host;
use std::collections::BTreeMap;

/// Take the names of `new`, the config now in force, in place of `old`'s: a
/// host `new` no longer has loses its name. Only for a config that is in
/// force: one that is merely parsed, as a refused reload's is, names nothing.
pub(crate) fn publish(
    old: Option<&BTreeMap<String, super::Host>>,
    new: &BTreeMap<String, super::Host>,
) {
    let removed = old
        .into_iter()
        .flat_map(BTreeMap::keys)
        .filter(|key| !new.contains_key(*key))
        .map(|key| (key.clone(), None));
    let current = new
        .iter()
        .map(|(key, host)| (key.clone(), host.display_name.clone()));
    crate::values::host_names::publish(removed.chain(current));
}

/// Name `key` for a test of text written where no config is in hand.
#[cfg(test)]
pub(crate) fn name_for_test(key: &str, name: &str) {
    crate::values::host_names::publish([(key.to_string(), Some(name.to_string()))]);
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
