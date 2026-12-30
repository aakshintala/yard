//! The factory's state as an activation's brief lists it
//! (`docs/design/roles.md`, section 3, part 8).
//!
//! Holds: The factory's lines, whole or narrowed to one ticket.
//!
//! Edit it for: What the brief says of the factory.

use std::collections::{BTreeMap, BTreeSet};

use super::{OpenCondition, Store, StoreError};
use crate::types::TicketId;

/// Everything the factory lines are picked from, each line written.
struct Factory {
    /// Each running ticket, with the host it is on.
    running: Vec<(i64, String, String)>,
    parked: Vec<(i64, String)>,
    waits: Vec<(OpenCondition, String)>,
    /// Each repo, whether its main is red, and its line.
    mains: Vec<(String, bool, String)>,
    /// Each host with caps, and its line.
    hosts: Vec<(String, String)>,
}

impl Store {
    /// The factory now, one line each, in the order of section 3, part 8:
    /// tickets running with step and host, parked tickets with reason and
    /// age, open wait conditions, each repo's main, and each host's lanes
    /// and builds in use of its caps. A parked ticket names its taker, the
    /// addressee of its open park topic, so a moved park names the new one.
    /// Each open wait condition (parks P2) is a line with its role, tickets
    /// waiting and age; a red main names its failed checks.
    ///
    /// Given a `ticket`, only what bears on it: its own running or parked
    /// line, its open blockers, the conditions on its repo, its host or
    /// itself, its repo's main while red or its merges held, its host while
    /// disconnected, paused or low on disk, and last one line counting the
    /// rest.
    pub(crate) fn factory_lines(
        &self,
        ticket: Option<TicketId>,
    ) -> Result<Vec<String>, StoreError> {
        // One read snapshot, so a park, its taker and its stop event agree
        // while another connection parks, releases or moves a ticket. A
        // caller already in a transaction has its own snapshot.
        let snapshot = match self.conn.is_autocommit() {
            true => Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?),
            false => None,
        };
        let lines = match ticket {
            Some(ticket) => self.factory_lines_about(ticket, self.factory()?)?,
            None => {
                let factory = self.factory()?;
                let running = factory.running.into_iter().map(|(_, _, line)| line);
                running
                    .chain(factory.parked.into_iter().map(|(_, line)| line))
                    .chain(factory.waits.into_iter().map(|(_, line)| line))
                    .chain(factory.mains.into_iter().map(|(_, _, line)| line))
                    .chain(factory.hosts.into_iter().map(|(_, line)| line))
                    .collect()
            }
        };
        drop(snapshot);
        Ok(lines)
    }

    fn factory(&self) -> Result<Factory, StoreError> {
        let now = self.now().0;
        let mut claims = self.conn.prepare(
            "SELECT ticket_id, holder FROM claims WHERE expires_at > ?1 ORDER BY ticket_id",
        )?;
        let claims: Vec<(i64, String)> = claims
            .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // A parked ticket keeps its claim and takes no lane (contracts.md),
        // so only a claim that takes one is running or in use.
        let mut taking = Vec::new();
        for (id, holder) in &claims {
            if crate::dispatcher::takes_lane(self, TicketId(*id))? {
                taking.push((*id, holder.clone()));
            }
        }
        let mut running = Vec::new();
        for (id, holder) in &taking {
            let (step, host) = self.current_step(TicketId(*id), holder)?;
            let line = format!("running t-{id}: {step} on {host}, held by {holder}");
            running.push((*id, host, line));
        }
        let mut open = self
            .conn
            .prepare("SELECT id FROM tickets WHERE state = 'open' ORDER BY id")?;
        let open: Vec<i64> = open
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let takers: BTreeMap<i64, String> = self
            .parks()?
            .into_iter()
            .map(|park| (park.ticket.0, park.taker))
            .collect();
        let mut parked = Vec::new();
        for id in open {
            let events = self.events(TicketId(id))?;
            if crate::dispatcher::stopped(&events).is_none() {
                continue;
            }
            let Some(stop) = events
                .iter()
                .rev()
                .find(|event| crate::dispatcher::STOPS.contains(&event.name.as_str()))
            else {
                continue;
            };
            let reason = stop
                .payload
                .get("reason")
                .and_then(|reason| reason.as_str())
                .unwrap_or(&stop.name);
            let minutes = (now - stop.at.0).max(0) / 60_000;
            let taker = match takers.get(&id) {
                Some(taker) => format!(" for {taker}"),
                None => String::new(),
            };
            parked.push((id, format!("parked t-{id}: {reason}{taker}, {minutes} min")));
        }
        let mut waits = Vec::new();
        for open in self.open_conditions()? {
            let minutes = (now - open.since.0).max(0) / 60_000;
            let mut line = format!(
                "wait {} for {}: {} tickets, {minutes} min",
                open.name,
                open.role,
                open.tickets.len()
            );
            if let Some(detail) = &open.detail {
                line += &format!("; {detail}");
            }
            waits.push((open, line));
        }
        let mut states = self.conn.prepare(
            "SELECT repo, state FROM main_states m
             WHERE seq = (SELECT max(seq) FROM main_states WHERE repo = m.repo) ORDER BY repo",
        )?;
        let mut mains = Vec::new();
        for row in states.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (repo, state) = row?;
            if self
                .split_config
                .as_ref()
                .and_then(|config| config.repos.get(&repo))
                .is_some_and(|settings| settings.access_only)
            {
                continue;
            }
            // A red main names its failed checks as its condition's alert
            // does, and so when no ticket waits on it and no condition is open.
            let red = state == "red";
            let failed = match red {
                true => self.main_failed(&repo)?,
                false => None,
            };
            let line = match failed {
                Some(failed) => format!("main {repo}: {state}; {failed}"),
                None => format!("main {repo}: {state}"),
            };
            mains.push((repo, red, line));
        }
        let mut caps = self
            .conn
            .prepare("SELECT host, lane_cap, build_cap FROM slots ORDER BY host")?;
        let caps: Vec<(String, i64, i64)> = caps
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut hosts = Vec::new();
        for (host, lanes, builds) in caps {
            let used = taking
                .iter()
                .filter(|(_, holder)| *holder == format!("run@{host}"))
                .count();
            let building = self
                .unfinished_jobs_on(&host)?
                .iter()
                .filter(|job| crate::service::gate::takes_a_slot(job.kind))
                .count();
            let line =
                format!("host {host}: lanes {used} of {lanes}, builds {building} of {builds}");
            hosts.push((host, line));
        }
        Ok(Factory {
            running,
            parked,
            waits,
            mains,
            hosts,
        })
    }

    /// The hosts `ticket` is marked for and is on: the host of its claim,
    /// else of its latest run. None before it has either.
    fn hosts_of(
        &self,
        ticket: TicketId,
        mark: Option<String>,
    ) -> Result<BTreeSet<String>, StoreError> {
        use rusqlite::OptionalExtension;
        let holder: Option<String> = self
            .conn
            .query_row(
                "SELECT holder FROM claims WHERE ticket_id = ?1 AND expires_at > ?2",
                [ticket.0, self.now().0],
                |row| row.get(0),
            )
            .optional()?;
        let on = match holder.as_deref().and_then(|h| h.strip_prefix("run@")) {
            Some(host) => Some(host.to_string()),
            None => self
                .conn
                .query_row(
                    "SELECT host FROM runs WHERE ticket_id = ?1 ORDER BY id DESC LIMIT 1",
                    [ticket.0],
                    |row| row.get(0),
                )
                .optional()?,
        };
        Ok(mark.into_iter().chain(on).collect())
    }

    fn factory_lines_about(
        &self,
        id: TicketId,
        factory: Factory,
    ) -> Result<Vec<String>, StoreError> {
        let ticket = self.ticket(id)?;
        let repo = ticket.repo;
        let hosts = self.hosts_of(id, ticket.host_mark)?;
        let mut lines = Vec::new();
        let (mut running, mut parked) = (0, 0);
        for (ticket, _, line) in factory.running {
            match ticket == id.0 {
                true => lines.push(line),
                false => running += 1,
            }
        }
        for (ticket, line) in factory.parked {
            match ticket == id.0 {
                true => lines.push(line),
                false => parked += 1,
            }
        }
        for blocker in self.open_blockers(id)? {
            lines.push(format!("{id} is blocked by {blocker}"));
        }
        let mut of_repo: BTreeSet<String> = ["github", "main", "release", "ci", "ci-queued"]
            .iter()
            .map(|kind| format!("{kind}:{repo}"))
            .collect();
        of_repo.insert("github".to_string());
        let of_host = |name: &str, host: &str| {
            name == format!("idle:{host}")
                || name == format!("host:{host}")
                || name.starts_with(&format!("host:{host}:"))
        };
        let mut waiting: BTreeSet<i64> = BTreeSet::new();
        let mut elsewhere = 0;
        let mut release_held = false;
        for (open, line) in &factory.waits {
            waiting.extend(
                open.tickets
                    .iter()
                    .map(|held| held.0)
                    .filter(|held| *held != id.0),
            );
            release_held |= open.name == super::release_condition(&repo);
            if of_repo.contains(&open.name)
                || hosts.iter().any(|host| of_host(&open.name, host))
                || open.tickets.contains(&id)
                || open.name == format!("stall:{id}")
                || open.name == format!("churn:{id}")
            {
                lines.push(line.clone());
            } else {
                elsewhere += 1;
            }
        }
        for (of, red, line) in factory.mains {
            if of == repo && (red || release_held) {
                lines.push(line);
            }
        }
        // Every host yardd knows: one with caps, or one a worker came from.
        let mut known: BTreeMap<String, Option<String>> = factory
            .hosts
            .into_iter()
            .map(|(host, line)| (host, Some(line)))
            .collect();
        let mut workers = self.conn.prepare("SELECT host FROM host_workers")?;
        for host in workers.query_map([], |row| row.get::<_, String>(0))? {
            known.entry(host?).or_default();
        }
        for host in &hosts {
            known.entry(host.clone()).or_default();
        }
        let stops = self.dispatch_stops()?;
        let (mut connected, all) = (0, known.len());
        for (host, line) in known {
            let condition = |name: String| factory.waits.iter().any(|(open, _)| open.name == name);
            let down = !self.host_connected(&host)? || condition(format!("host:{host}"));
            connected += usize::from(!down);
            if !hosts.contains(&host) {
                continue;
            }
            let mut wrong = Vec::new();
            if down {
                wrong.push("disconnected".to_string());
            }
            let paused: Vec<String> = stops
                .iter()
                .filter(|stop| stop.host == host)
                .map(|stop| stop.step())
                .collect();
            if !paused.is_empty() {
                wrong.push(format!("paused for {}", paused.join(", ")));
            }
            if condition(format!("host:{host}:disk")) {
                wrong.push("low on disk".to_string());
            }
            if !wrong.is_empty() {
                let line = line.unwrap_or_else(|| format!("host {host}"));
                lines.push(format!("{line}; {}", wrong.join("; ")));
            }
        }
        lines.push(format!(
            "elsewhere: {running} running, {parked} parked, {} waiting, \
             {connected} of {all} hosts connected, {elsewhere} open conditions; \
             yard status for the rest",
            waiting.len()
        ));
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::ports::clock::SystemClock;
    use crate::store::testing::ticket;

    /// A copy of the database at `template`, opened, with another connection
    /// that parks t-1 (its stop event, then its park topic) at the
    /// `fire_at`-th progress callback of the store's next statements.
    fn store_parked_at(
        template: &std::path::Path,
        copy: &std::path::Path,
        fire_at: usize,
    ) -> (Store, Arc<AtomicUsize>) {
        std::fs::copy(template, copy).unwrap();
        let mut store = Store::open(copy, Arc::new(SystemClock)).unwrap();
        let other = rusqlite::Connection::open(copy).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let _ = store.conn.progress_handler(
            1,
            Some(move || {
                if counter.fetch_add(1, Ordering::SeqCst) + 1 == fire_at {
                    other
                        .execute(
                            "INSERT INTO events (ticket_id, name, payload, at)
                             VALUES (1, 'parked', '{\"reason\":\"questions\"}', 0)",
                            [],
                        )
                        .unwrap();
                    other
                        .execute(
                            "INSERT INTO posts (at, sender, addressee, kind, ticket, body)
                             VALUES (0, 'yardd', 'surveyor', 'park', 1, '')",
                            [],
                        )
                        .unwrap();
                }
                false
            }),
        );
        (store, calls)
    }

    #[test]
    fn a_parked_line_always_names_its_taker_while_another_connection_parks() {
        let dir = crate::testing::temp_path("factory-snapshot");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let template = dir.join("template.db");
        drop({
            let store = Store::open(&template, Arc::new(SystemClock)).unwrap();
            ticket(&store, "parked meanwhile", &[]);
            store
        });
        let copy = dir.join("copy.db");
        // How many progress callbacks one call makes.
        let (store, calls) = store_parked_at(&template, &copy, usize::MAX);
        store.factory_lines(None).unwrap();
        let total = calls.load(Ordering::SeqCst);
        drop(store);
        assert!(total > 1);
        // The other connection parks the ticket at the k-th callback, for
        // every k the call reaches. A parked line must name its taker
        // whatever k is: the park, its taker and its stop event come from
        // one snapshot.
        for k in 1..=total {
            let (store, _) = store_parked_at(&template, &copy, k);
            for line in store.factory_lines(None).unwrap() {
                if line.starts_with("parked ") {
                    assert!(
                        line.contains(" for surveyor,"),
                        "no taker at call {k}: {line}"
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
