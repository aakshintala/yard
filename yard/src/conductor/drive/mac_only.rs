//! CI failures limited to a repo's platform checks (repos.md section 2):
//! route a fix to the platform where it can reproduce, respecting role marks
//! and saved work, and explain the choice in its brief.
//!
//! Holds: `Conductor::ci_platform`, `to_mac`, `to_linux`, `platform_only_checks`.
//!
//! Edit it for: Which CI failure moves a fix between Mac and Linux, and what
//! its fix job is told of it.

use super::*;
use crate::config::HostKind;

/// Match a whole check name: `*` alone is special, everything else literal.
fn check_matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*').peekable();
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    false
}

/// Only route when every failed name matches this platform and not the other.
fn platform_only_checks<'a>(
    failed: &'a [String],
    platform: &[String],
    other: &[String],
) -> Option<&'a [String]> {
    let matches = |patterns: &[String], name: &str| {
        patterns.iter().any(|pattern| check_matches(pattern, name))
    };
    (!failed.is_empty()
        && failed
            .iter()
            .all(|name| matches(platform, name) && !matches(other, name)))
    .then_some(failed)
}

impl Conductor<'_> {
    /// Route CI fixes according to the failed platform, when configured.
    pub(super) fn ci_platform(
        &self,
        ticket: &Ticket,
        failed: &[String],
    ) -> Result<Option<String>, Halt> {
        match self.to_mac(ticket, failed)? {
            Some(note) => Ok(Some(note)),
            None => self.to_linux(ticket, failed),
        }
    }

    /// Route Linux-only CI failures away from a Mac when an unmarked Linux
    /// host can take the ticket. A refusal leaves the Mac fix runnable.
    pub(super) fn to_linux(
        &self,
        ticket: &Ticket,
        failed: &[String],
    ) -> Result<Option<String>, Halt> {
        let checks = self.settings().linux_checks();
        let mac_checks = self.settings().mac_checks();
        if platform_only_checks(failed, &checks, &mac_checks).is_none() {
            return Ok(None);
        }
        let facts = self.host_facts();
        let names = failed
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let on_mac = facts.kinds.get(&self.host).copied().flatten() == Some(HostKind::Mac);
        if !on_mac {
            let events = self.store.events(ticket.id)?;
            let moved_here = events
                .iter()
                .rev()
                .find(|event| event.name == "placement.moved" || event.name == "fix.done")
                .is_some_and(|event| {
                    event.name == "placement.moved"
                        && event.payload["why"] == "linux_ci"
                        && event.payload["to"] == self.host
                });
            return Ok(moved_here.then(|| format!("## CI fails only on Linux\n\nCI failed only in {names}, which run on Linux; this job moved here to reproduce them.\n")));
        }
        let note = format!(
            "## CI fails only on Linux\n\nCI failed only in {names}, which run on Linux and may not reproduce here.\n"
        );
        let mut unmarked = self.store.ticket(ticket.id)?;
        unmarked.host_mark = None;
        let config = self.settings().config();
        let rule = crate::dispatcher::kind_rule(&config, &unmarked);
        let target = facts
            .marks
            .iter()
            .find(|(host, refusal)| {
                refusal.is_none()
                    && !facts.only_marked.contains(*host)
                    && facts.kinds.get(*host).copied().flatten() == Some(HostKind::Linux)
                    && rule.admits(Some(HostKind::Linux))
            })
            .map(|(host, _)| host.clone());
        let Some(target) = target else {
            return Ok(Some(note));
        };
        let result = self.store.write_held(self.held(ticket.id), || {
            let current = self.store.ticket(ticket.id)?;
            let events = self.store.events(ticket.id)?;
            if current.host_mark.is_some() {
                if current.host_mark.as_deref() != Some(self.host.as_str()) {
                    return Ok(false);
                }
                let by = events
                    .iter()
                    .rev()
                    .find(|event| event.name == "ticket.marked")
                    .and_then(|event| event.payload["by"].as_str());
                if by != Some(crate::store::YARDD) {
                    return Ok(false);
                }
                self.store
                    .set_host_mark(ticket.id, None, crate::store::YARDD)?;
            }
            match self.store.move_off(
                ticket.id,
                &self.host,
                &target,
                crate::store::MoveWhy::LinuxCi,
            )? {
                crate::store::LaneMove::Moved(_) => Ok(true),
                _ => Err(StoreError::Refused {
                    ticket: ticket.id,
                    reason: "work is not saved".to_string(),
                }),
            }
        });
        match result {
            Ok(true) => Err(Halt::Wait(Step::Fix, Wait::Marked(target))),
            Ok(false) | Err(StoreError::Refused { .. }) => Ok(Some(note)),
            Err(error) => Err(Halt::Error(error.into())),
        }
    }

    /// Before a fix job for CI that failed in `failed`: when they are all
    /// `mac_checks`, the ticket is marked for a connected Mac host and
    /// moved there if this pass runs elsewhere, and the section its brief
    /// adds is returned. `None` when the failure is not macOS-only. A
    /// ticket marked for a host that is not a Mac, or with no Mac host that
    /// may take it, parks `ci_failed` at `fix` naming the platform.
    pub(super) fn to_mac(
        &self,
        ticket: &Ticket,
        failed: &[String],
    ) -> Result<Option<String>, Halt> {
        let mac_checks = self.settings().mac_checks();
        let linux_checks = self.settings().linux_checks();
        let Some(checks) = platform_only_checks(failed, &mac_checks, &linux_checks) else {
            return Ok(None);
        };
        let named = checks
            .iter()
            .map(|check| format!("`{check}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let park = |why: String| {
            Err(Halt::Park(ParkReport {
                step: Step::Fix,
                reason: ParkReason::CiFailed,
                seen: format!("CI fails only in {named}, which run on mac, and {why}"),
                logs: Vec::new(),
            }))
        };
        // The mark is read before the host facts, so a mark set while they
        // are read is met only by the recheck under the claim.
        let marked = self.store.ticket(ticket.id)?.host_mark;
        let facts = self.host_facts();
        let is_mac = |host: &str| facts.kinds.get(host).copied().flatten() == Some(HostKind::Mac);
        let host = match marked.as_deref() {
            Some(mark) if is_mac(mark) => mark.to_string(),
            // A role's mark for another host is kept, as a diagnosis keeps
            // it (D-823-1).
            Some(mark) => {
                return park(format!(
                    "a role marked {} host:{mark}, which is not a connected mac host",
                    ticket.id
                ));
            }
            None => {
                let takes =
                    |host: &str| is_mac(host) && facts.marks.get(host).is_some_and(Option::is_none);
                let host = match takes(&self.host) {
                    true => Some(self.host.clone()),
                    false => facts.marks.keys().find(|host| takes(host)).cloned(),
                };
                match host {
                    Some(host) => host,
                    None => {
                        return park(format!(
                            "no connected mac host can take {}: connect one, or mark the \
                             ticket for one",
                            ticket.id
                        ));
                    }
                }
            }
        };
        let moved = match marked.as_deref() != Some(host.as_str()) || self.host != host {
            true => self.mark_for_mac(ticket, &host)?,
            false => false,
        };
        // A move releases the claim: the pass on the Mac starts the job.
        if moved || self.host != host {
            return Err(Halt::Wait(Step::Fix, Wait::Marked(host)));
        }
        Ok(Some(format!(
            "## CI fails only on mac\n\nCI failed only in {named}, which run on macOS; \
             no other check failed, so a Linux host does not meet this failure. This job \
             runs on {host}, a mac host: run the failing tests here, where they fail as \
             in CI.\n"
        )))
    }

    /// Mark the ticket `host:<host>` under the claim, and move its
    /// placement there when it is placed on another host, which releases
    /// the claim; true when it moved. A move refused (unsaved work) parks
    /// with its reason.
    fn mark_for_mac(&self, ticket: &Ticket, host: &str) -> Result<bool, Halt> {
        let written = self.store.write_held(self.held(ticket.id), || {
            // A role may have marked the ticket since `to_mac` read the mark:
            // a hand mark for another host is kept (D-823-1).
            let marked = self.store.ticket(ticket.id)?.host_mark;
            if let Some(other) = marked.as_deref().filter(|other| *other != host) {
                return Err(StoreError::Refused {
                    ticket: ticket.id,
                    reason: format!(
                        "a role marked it host:{other}, which is not the mac host {host}",
                        host = crate::config::shown_host(host)
                    ),
                });
            }
            let events = self.store.events(ticket.id)?;
            match placed(&events).filter(|from| *from != host) {
                Some(from) => {
                    let from = from.to_string();
                    self.store
                        .move_placement(ticket.id, &from, host, crate::store::YARDD, false)
                        .map(|_| true)
                }
                None => self
                    .store
                    .set_host_mark(ticket.id, Some(host), crate::store::YARDD)
                    .map(|_| false),
            }
        });
        match written {
            Ok(moved) => Ok(moved),
            Err(StoreError::Refused { reason, .. }) => Err(Halt::Park(ParkReport {
                step: Step::Fix,
                reason: ParkReason::CiFailed,
                seen: format!(
                    "CI fails only on mac, and the mark or move to host {host} was refused: {reason}",
                    host = crate::config::shown_host(host)
                ),
                logs: Vec::new(),
            })),
            Err(error) => Err(Halt::Error(error.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_failure_is_mac_only_when_every_failed_check_is_a_mac_check() {
        let mac = names(&["check-macos"]);
        assert!(platform_only_checks(&names(&["check-macos"]), &mac, &[]).is_some());
        assert!(platform_only_checks(&names(&["check-macos", "check"]), &mac, &[]).is_none());
        assert!(platform_only_checks(&names(&["check"]), &mac, &[]).is_none());
        assert!(platform_only_checks(&[], &mac, &[]).is_none());
        assert!(platform_only_checks(&names(&["check-macos"]), &[], &[]).is_none());
    }
}
