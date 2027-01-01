//! The config in force in `yardd`, which `yard config reload` replaces in
//! one step (`docs/design/settings.md`, "`yard config reload`").
//!
//! Every component holds a [`Live`] and reads the config in force at each
//! use with [`Live::get`], never a copy taken at start. What one use reads
//! it keeps to its end: a running job keeps the config it started with.
//!
//! Holds: The config in force (`Live`), which every component of `yardd` reads
//! at each use; `yard config reload` and its `config.reloaded` record
//! (`docs/design/settings.md`); the one copy of a config its holders keep
//! (`shared_copy`).
//!
//! Edit it for: What a reload checks, refuses or records.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use super::Config;

/// A copy of `config` to keep, shared with every holder of an equal one. A
/// pass and each store it opens keep the config to their end, so a copy
/// each is most of what 22 passes under way add to `yardd`'s memory.
pub(crate) fn shared_copy(config: &Config) -> Arc<Config> {
    static COPIES: Mutex<Vec<Weak<Config>>> = Mutex::new(Vec::new());
    let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
    copies.retain(|copy| copy.strong_count() > 0);
    if let Some(same) = copies
        .iter()
        .filter_map(Weak::upgrade)
        .find(|copy| **copy == *config)
    {
        return same;
    }
    let copy = Arc::new(config.clone());
    copies.push(Arc::downgrade(&copy));
    copy
}

/// A handle on the config in force. Clones share it: a reload through one
/// is seen through all.
#[derive(Debug, Clone)]
pub struct Live(Arc<RwLock<Loaded>>);

#[derive(Debug)]
struct Loaded {
    config: Arc<Config>,
    /// The file's keys as they were read: what a reload compares against.
    file: toml::Table,
}

impl Live {
    /// `config` in force, with the file's keys as [`Config::load_with_file`]
    /// read them.
    pub(crate) fn loaded(config: Config, file: toml::Table) -> Live {
        super::publish_host_names(None, &config.hosts);
        Live(Arc::new(RwLock::new(Loaded {
            config: Arc::new(config),
            file,
        })))
    }

    /// The config in force now. Hold it for one use; take it again for the
    /// next.
    pub fn get(&self) -> Arc<Config> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .config
            .clone()
    }

    /// The file's keys the config in force was read from.
    pub(crate) fn file(&self) -> toml::Table {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .file
            .clone()
    }

    /// Put `config`, read from `file`, in force, in one step.
    pub fn replace(&self, config: Config, file: toml::Table) {
        let mut loaded = self.0.write().unwrap_or_else(PoisonError::into_inner);
        super::publish_host_names(Some(&loaded.config.hosts), &config.hosts);
        *loaded = Loaded {
            config: Arc::new(config),
            file,
        };
    }
}

impl From<Config> for Live {
    /// A config parsed from text, as tests make one: no file's keys to
    /// compare a reload against, so a reload names every key it has.
    fn from(config: Config) -> Live {
        Live::loaded(config, toml::Table::new())
    }
}

impl From<&Live> for Live {
    fn from(live: &Live) -> Live {
        live.clone()
    }
}

/// The keys that differ between two readings of the file, as dotted names
/// in file order of the key path (`waits.alert_after_minutes`,
/// `repos."o/r".check`). A table is walked to its leaves; an array, of
/// values or of tables, is one key. Values are never part of the answer.
pub(crate) fn changed_keys(old: &toml::Table, new: &toml::Table) -> Vec<String> {
    let mut changed = Vec::new();
    walk(&mut changed, "", old, new);
    changed
}

fn walk(changed: &mut Vec<String>, prefix: &str, old: &toml::Table, new: &toml::Table) {
    let empty = toml::Table::new();
    let mut keys: BTreeMap<&str, (Option<&toml::Value>, Option<&toml::Value>)> = BTreeMap::new();
    for (key, value) in old {
        keys.entry(key).or_default().0 = Some(value);
    }
    for (key, value) in new {
        keys.entry(key).or_default().1 = Some(value);
    }
    for (key, (was, is)) in keys {
        let name = format!("{prefix}{}", key_name(key));
        match (table(was), table(is)) {
            (Some(was), Some(is)) => walk(changed, &format!("{name}."), was, is),
            (Some(was), None) if is.is_none() => walk(changed, &format!("{name}."), was, &empty),
            (None, Some(is)) if was.is_none() => walk(changed, &format!("{name}."), &empty, is),
            _ if was != is => changed.push(name),
            _ => {}
        }
    }
}

fn table(value: Option<&toml::Value>) -> Option<&toml::Table> {
    match value {
        Some(toml::Value::Table(table)) => Some(table),
        _ => None,
    }
}

/// A key as the file writes it: bare when it can be, else quoted.
pub(crate) fn key_name(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    match bare {
        true => key.to_string(),
        false => format!("{key:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn a_reload_names_each_changed_leaf_and_no_value() {
        let old = table(
            "database = \"a.db\"\n[waits]\nalert_after_minutes = 30\nci_minutes = 5\n\
             [repos.\"o/r\"]\ncheck = [\"make\"]\n[models]\nbuild = [\"m1\"]\n",
        );
        let new = table(
            "database = \"a.db\"\n[waits]\nalert_after_minutes = 45\nci_minutes = 5\n\
             [repos.\"o/r\"]\ncheck = [\"make\", \"test\"]\n[models]\nbuild = [\"m1\"]\n\
             [console]\nstuck = 1\n",
        );
        assert_eq!(
            changed_keys(&old, &new),
            [
                "console.stuck",
                "repos.\"o/r\".check",
                "waits.alert_after_minutes"
            ]
        );
        assert!(changed_keys(&old, &old).is_empty());
        // A key that went is named as one that came is.
        assert_eq!(changed_keys(&new, &old)[0], "console.stuck");
    }

    #[test]
    fn a_replaced_config_is_seen_through_every_clone() {
        let text = crate::config::testing::full("yard.db");
        let config = Config::parse(&text, &crate::testing::temp_path("live-config")).unwrap();
        let live = Live::from(config.clone());
        let held = live.clone();
        let before = held.get();
        let mut next = config;
        next.waits.alert_after_minutes += 1;
        live.replace(next, toml::Table::new());
        assert_eq!(
            held.get().waits.alert_after_minutes,
            before.waits.alert_after_minutes + 1
        );
        // What one use took it keeps.
        assert_ne!(
            before.waits.alert_after_minutes,
            held.get().waits.alert_after_minutes
        );
    }
}
