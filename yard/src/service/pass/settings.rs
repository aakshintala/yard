//! The hosts a pass's conductor may mark a ticket for.

use super::Shared;
use crate::conductor::HostFacts;
use crate::config::Config;
use crate::dispatcher;

/// What a pass's conductor reads of the hosts: the refusals of a mark and
/// the OS each host reports, read again on every use, never held: they
/// depend on which workers are connected and what each lists, which change
/// during a pass, under one config.
pub(super) struct Settings<'a> {
    pub(super) config: &'a Config,
    pub(super) live: Option<&'a crate::config::Live>,
    pub(super) shared: &'a Shared,
    pub(super) row: &'a crate::store::Ticket,
}

impl Settings<'_> {
    pub(super) fn read(&self) -> HostFacts {
        let now = self.live.map(crate::config::Live::get);
        let config = now.as_deref().unwrap_or(self.config);
        HostFacts {
            marks: dispatcher::mark_refusals(config, Some(self.shared), self.row),
            kinds: dispatcher::host_kinds(config, Some(self.shared)),
            only_marked: dispatcher::only_marked_hosts(config, self.shared),
        }
    }
}

#[cfg(test)]
mod tests;
