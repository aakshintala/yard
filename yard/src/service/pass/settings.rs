//! What a pass's conductor reads of the config.

use std::rc::Rc;
use std::sync::Arc;

use super::{Shared, conductor_config};
use crate::conductor;
use crate::config::Config;
use crate::dispatcher;

/// What a pass's conductor reads of the config: the settings in force now,
/// held while the config is the same one, and the host refusals read again
/// on every read, never held with them: they depend on which workers are
/// connected and what each lists, which change during a pass.
pub(super) struct Settings<'a> {
    pub(super) config: &'a Config,
    pub(super) live: Option<&'a crate::config::Live>,
    pub(super) shared: &'a Shared,
    pub(super) repo: &'a str,
    pub(super) host: &'a str,
    pub(super) held_by: &'a str,
    pub(super) row: &'a crate::store::Ticket,
    pub(super) cache: std::cell::RefCell<Option<(Arc<Config>, Rc<conductor::Config>)>>,
}

impl Settings<'_> {
    fn of(&self, config: &Config) -> conductor::Config {
        conductor::Config {
            host_marks: dispatcher::mark_refusals(config, Some(self.shared), self.row),
            host_kinds: dispatcher::host_kinds(config, Some(self.shared)),
            ..conductor_config(config, self.repo, self.host, self.held_by)
        }
    }

    /// What the pass began with.
    pub(super) fn began(&self) -> conductor::Config {
        self.of(self.config)
    }

    pub(super) fn read(&self) -> Rc<conductor::Config> {
        let Some(live) = self.live else {
            return Rc::new(self.began());
        };
        let now = live.get();
        let mut cache = self.cache.borrow_mut();
        let held = match cache.as_ref() {
            Some((seen, held)) if Arc::ptr_eq(seen, &now) => held.clone(),
            _ => {
                let made = Rc::new(self.of(&now));
                *cache = Some((now.clone(), made.clone()));
                made
            }
        };
        let marks = dispatcher::mark_refusals(&now, Some(self.shared), self.row);
        let kinds = dispatcher::host_kinds(&now, Some(self.shared));
        if held.host_marks == marks && held.host_kinds == kinds {
            return held;
        }
        Rc::new(conductor::Config {
            host_marks: marks,
            host_kinds: kinds,
            ..(*held).clone()
        })
    }
}

#[cfg(test)]
mod tests;
