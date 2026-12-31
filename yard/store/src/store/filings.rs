//! Tickets the conductor files on its own (a flaky test, a host that fails a
//! test the base passes), each once per test name across every record, and
//! the flake record: every `flake.seen`, by test and host.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, ToSql, params};
use serde_json::{Value, json};

use super::{Held, NewTicket, Store, StoreError, TicketState};
use crate::values::ids::{CommitSha, TicketId, Timestamp};

/// The title of a flake ticket, before the test's name as the parser prints
/// it. One filed by hand is matched to its test only by this exact title.
pub const FLAKY_TITLE: &str = "Flaky test: ";

/// The events that file a ticket for a test, which its `test` field names.
const FILINGS: [&str; 2] = ["flake.filed", "host.filed"];

/// How [`Store::file_seen_unless_quarantined`] treats a sighting beyond the
/// ordinary rules (t-978).
#[derive(Debug, Clone, Copy)]
pub struct Quarantine<'a> {
    /// Each test main quarantines with the ticket its entry names.
    pub listed: &'a [(String, TicketId)],
    /// Whether a test not quarantined may file or open a ticket; false when
    /// the repo sets `file_flake_tickets = false`.
    pub filing: bool,
}

/// One test of `yard flake list`: its flake ticket, its sightings in the
/// window by host, and every sighting it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlakeLine {
    pub test: String,
    /// Its newest flake ticket ([`Store::flake_ticket`]), open or closed.
    pub ticket: Option<TicketId>,
    /// Whether that ticket is closed: none is open, and the test has not
    /// been seen often enough since to file a new one.
    pub closed: bool,
    /// Each host that saw it in the window and how often, by host name.
    pub hosts: Vec<(String, u64)>,
    pub total: u64,
}

impl FlakeLine {
    /// Its sightings in the window, every host's.
    pub fn recent(&self) -> u64 {
        self.hosts.iter().map(|(_, seen)| seen).sum()
    }
}

impl Store {
    /// The ticket filed for `test`, in any state: the newest a `flake.filed`
    /// or `host.filed` names for it by its `test` field; else a ticket filed
    /// by hand whose title is exactly [`FLAKY_TITLE`] and the name, an open
    /// one before a closed one, the newest first.
    pub fn flake_ticket(&self, test: &str) -> Result<Option<TicketId>, StoreError> {
        self.flake_ticket_where(test, None)
    }

    /// [`Store::flake_ticket`] among the tickets of `repo` only: the same
    /// test name in another repo is another repo's flake.
    pub fn flake_ticket_in(&self, repo: &str, test: &str) -> Result<Option<TicketId>, StoreError> {
        self.flake_ticket_where(test, Some(repo))
    }

    /// Every ticket of `repo` filed for `test`, or titled as its flake.
    pub(super) fn flake_tickets_in(
        &self,
        repo: &str,
        test: &str,
    ) -> Result<Vec<TicketId>, StoreError> {
        // CROSS JOIN keeps `events` first. SQLite otherwise reads all of
        // `events` once for each ticket.
        let mut statement = self.conn.prepare(
            "SELECT t.id FROM events e
             CROSS JOIN tickets t ON 't-' || t.id = json_extract(e.payload, '$.ticket')
             WHERE e.name IN (?1, ?2) AND json_extract(e.payload, '$.test') = ?3
               AND t.repo = ?4
             UNION
             SELECT id FROM tickets WHERE title = ?5 AND repo = ?4",
        )?;
        let title = format!("{FLAKY_TITLE}{test}");
        let tickets = statement
            .query_map(params![FILINGS[0], FILINGS[1], test, repo, title], |row| {
                row.get(0).map(TicketId)
            })?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    fn flake_ticket_where(
        &self,
        test: &str,
        repo: Option<&str>,
    ) -> Result<Option<TicketId>, StoreError> {
        let filed: Option<String> = self
            .conn
            .query_row(
                "SELECT json_extract(e.payload, '$.ticket') FROM events e
                 LEFT JOIN tickets t ON 't-' || t.id = json_extract(e.payload, '$.ticket')
                 WHERE e.name IN (?1, ?2) AND json_extract(e.payload, '$.test') = ?3
                   AND (?4 IS NULL OR t.repo = ?4)
                 ORDER BY e.seq DESC LIMIT 1",
                params![FILINGS[0], FILINGS[1], test, repo],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = filed.and_then(|id| id.parse::<TicketId>().ok()) {
            return Ok(Some(id));
        }
        let open = super::text(&TicketState::Open)?;
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM tickets WHERE title = ?1 AND (?3 IS NULL OR repo = ?3)
                 ORDER BY state = ?2 DESC, id DESC LIMIT 1",
                params![format!("{FLAKY_TITLE}{test}"), open, repo],
                |row| row.get(0).map(TicketId),
            )
            .optional()?)
    }

    /// [`Store::flake_ticket`] when that ticket is open.
    pub fn open_flake_ticket(&self, test: &str) -> Result<Option<TicketId>, StoreError> {
        match self.flake_ticket(test)? {
            Some(id) if self.ticket(id)?.state != TicketState::Closed => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    /// [`Store::flake_ticket_in`] when that ticket is open.
    pub fn open_flake_ticket_in(
        &self,
        repo: &str,
        test: &str,
    ) -> Result<Option<TicketId>, StoreError> {
        match self.flake_ticket_in(repo, test)? {
            Some(id) if self.ticket(id)?.state != TicketState::Closed => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    /// The tests a check's base run found failing on main's code on a host
    /// (`host.filed`) whose host ticket is open and of `repo`, each with
    /// that ticket, by name, each once. Only a ticket titled
    /// `Host fails test: <name>` counts: the one filed for a check timing
    /// out names no test (order.md section 4, main's known failing tests).
    pub fn open_host_failures(&self, repo: &str) -> Result<Vec<(String, TicketId)>, StoreError> {
        let open = super::text(&TicketState::Open)?;
        let mut statement = self.conn.prepare(
            "SELECT json_extract(e.payload, '$.test'), t.id FROM events e
             JOIN tickets t ON 't-' || t.id = json_extract(e.payload, '$.ticket')
             WHERE e.name = 'host.filed' AND t.repo = ?1 AND t.state = ?2
               AND t.title = 'Host fails test: ' || json_extract(e.payload, '$.test')
             ORDER BY json_extract(e.payload, '$.test'), e.seq DESC",
        )?;
        let rows = statement
            .query_map(params![repo, open], |row| {
                Ok((row.get::<_, String>(0)?, TicketId(row.get(1)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut tests: Vec<(String, TicketId)> = Vec::new();
        for (test, ticket) in rows {
            if !tests.iter().any(|(known, _)| *known == test) {
                tests.push((test, ticket));
            }
        }
        Ok(tests)
    }

    /// The open ticket of `repo` marked as the fix for its red main first
    /// (order.md section 4), when one is.
    pub fn red_main_fix(&self, repo: &str) -> Result<Option<TicketId>, StoreError> {
        let open = super::text(&TicketState::Open)?;
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM tickets
                 WHERE repo = ?1 AND state = ?2 AND fixes_main_at IS NOT NULL
                 ORDER BY fixes_main_at, id LIMIT 1",
                params![repo, open],
                |row| row.get(0).map(TicketId),
            )
            .optional()?)
    }

    /// How many `flake.seen` name `test`, on every record.
    pub fn flake_sightings(&self, test: &str) -> Result<u64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM events
             WHERE name = 'flake.seen' AND json_extract(payload, '$.test') = ?1",
            [test],
            |row| row.get::<_, i64>(0).map(|n| n.max(0) as u64),
        )?)
    }

    /// Every test some `flake.seen` names: its flake ticket and whether it is
    /// closed, its
    /// sightings since `since` per host, and its total, most sightings since
    /// `since` first, then the most in all, then by name. A sighting from
    /// before `flake.seen` carried a host was CI's.
    pub fn flake_list(&self, since: Timestamp) -> Result<Vec<FlakeLine>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(payload, '$.test'),
                    COALESCE(json_extract(payload, '$.host'), 'ci'), at
             FROM events WHERE name = 'flake.seen'",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut tests: BTreeMap<String, (BTreeMap<String, u64>, u64)> = BTreeMap::new();
        for (test, host, at) in rows {
            let Some(test) = test else { continue };
            let (hosts, total) = tests.entry(test).or_default();
            *total += 1;
            if at >= since.0 {
                *hosts.entry(host).or_default() += 1;
            }
        }
        let mut lines = Vec::new();
        for (test, (hosts, total)) in tests {
            let ticket = self.flake_ticket(&test)?;
            let closed = match ticket {
                Some(id) => self.ticket(id)?.state == TicketState::Closed,
                None => false,
            };
            lines.push(FlakeLine {
                ticket,
                closed,
                test,
                hosts: hosts.into_iter().collect(),
                total,
            });
        }
        lines.sort_by(|a, b| {
            (b.recent(), b.total)
                .cmp(&(a.recent(), a.total))
                .then_with(|| a.test.cmp(&b.test))
        });
        Ok(lines)
    }

    /// Whether any ticket's record has an event `name` whose payload's `test`
    /// is `test`.
    pub fn sighted(&self, name: &str, test: &str) -> Result<bool, StoreError> {
        self.sighted_by(name, "test", &test)
    }

    /// Whether any ticket's record has an event `name` whose payload's
    /// `field` is `value`.
    fn sighted_by(&self, name: &str, field: &str, value: &dyn ToSql) -> Result<bool, StoreError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM events
                 WHERE name = ?1 AND json_extract(payload, '$.' || ?2) = ?3 LIMIT 1",
                params![name, field, value],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Inside the caller's transaction: for each `(key, ticket)` in `file`
    /// whose key no event `filed` names in its payload's `field` yet, create
    /// the ticket and append `filed` with `{field: key, ticket}` to `on`'s
    /// record. Returns the tickets created.
    pub(super) fn file_each<K: ToSql + serde::Serialize>(
        &self,
        on: TicketId,
        filed: &str,
        field: &str,
        file: &[(K, NewTicket)],
    ) -> Result<Vec<TicketId>, StoreError> {
        let mut created = Vec::new();
        for (key, new) in file {
            if self.sighted_by(filed, field, key)? {
                continue;
            }
            created.push(self.file_one(on, filed, field, key, new)?);
        }
        Ok(created)
    }

    /// Inside the caller's transaction: create `new` and append `filed` with
    /// `{field: key, ticket}` to `on`'s record, whether or not `key` was
    /// filed before.
    fn file_one<K: ToSql + serde::Serialize + ?Sized>(
        &self,
        on: TicketId,
        filed: &str,
        field: &str,
        key: &K,
        new: &NewTicket,
    ) -> Result<TicketId, StoreError> {
        let ticket = self.insert_ticket(new, super::YARDD)?.id;
        let payload = json!({ field: key, "ticket": ticket });
        self.append_event(on, filed, &payload)?;
        Ok(ticket)
    }

    /// One transaction under the claim: for each `(test, ticket)` in `file`
    /// whose test no event `filed` names yet on any record, create the ticket
    /// and append `filed` with `{test, ticket}` to the held ticket's record;
    /// then append each of `then`. Returns the tickets created. Checking and
    /// filing in one transaction means no test is filed twice, by a pass that
    /// died partway or by two lanes at once.
    pub fn file_once(
        &self,
        held: Held<'_>,
        filed: &str,
        file: &[(String, NewTicket)],
        then: &[(String, Value)],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let created = self.file_each(held.ticket, filed, "test", file)?;
            for (name, payload) in then {
                self.append_event(held.ticket, name, payload)?;
            }
            Ok(created)
        })
    }

    /// [`Store::file_once`] for the tests in `file` that some record's event
    /// `seen` already names in its payload's `test`: a repeat sighting. The
    /// earlier sightings are read inside the same transaction, before `then`
    /// is appended, so of two first sightings of one test the later one sees
    /// the earlier and files. A test whose ticket ([`Store::flake_ticket`])
    /// is open is not filed again, and a sighting is noted on it when a
    /// flake ticket closed into it. A sighting of a test whose ticket is
    /// closed opens that ticket again, whatever the close's reason
    /// ([`Store::reopen_sighted`], D-1213-1). Only a host ticket closed for
    /// a reason other than quiet stays closed: a test sighted again after
    /// that close, counting only the sightings since it, gets a new flake
    /// ticket whose body names the closed one (D-478-1).
    #[cfg(any(test, feature = "test-support"))]
    pub fn file_seen_before(
        &self,
        held: Held<'_>,
        seen: &str,
        filed: &str,
        file: &[(String, NewTicket)],
        then: &[(String, Value)],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.file_seen_unless_quarantined(
            held,
            seen,
            filed,
            file,
            Quarantine {
                listed: &[],
                filing: true,
            },
            then,
        )
    }

    /// [`Store::file_seen_before`], except that a test of `file` main's
    /// quarantine directory names (`quarantine.listed`: each test with the ticket
    /// its entry names) is not filed when that ticket exists and is not closed:
    /// `flake.sighted` is appended to that ticket's record instead
    /// (D-978-1). An entry whose ticket is closed or not found quarantines
    /// nothing, so the test files as before (D-978-2). With `filing` false
    /// in `quarantine` (the repo sets `file_flake_tickets = false`) a quarantined test is
    /// still noted on its listed ticket, and every other test files and opens
    /// nothing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn file_seen_unless_quarantined(
        &self,
        held: Held<'_>,
        seen: &str,
        filed: &str,
        file: &[(String, NewTicket)],
        quarantine: Quarantine<'_>,
        then: &[(String, Value)],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.file_seen_with_lacks(
            held,
            seen,
            filed,
            file,
            quarantine,
            then,
            &CommitSha(String::new()),
            &[],
        )
    }

    /// File sightings, retaining those from heads that lack a merged fix.
    #[allow(clippy::too_many_arguments)]
    pub fn file_seen_with_lacks(
        &self,
        held: Held<'_>,
        seen: &str,
        filed: &str,
        file: &[(String, NewTicket)],
        quarantine: Quarantine<'_>,
        then: &[(String, Value)],
        commit: &CommitSha,
        lacks: &[String],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            let mut repeats = Vec::new();
            let mut again = Vec::new();
            let repo = self.ticket(held.ticket)?.repo;
            for (test, ticket) in file {
                let identity = crate::values::failure_identity::identity(test);
                if lacks.iter().any(|name| name == identity) {
                    if let Some(known) = self.flake_ticket_in(&repo, identity)? {
                        self.note_lacks_fix(known, identity, held.ticket, commit)?;
                    }
                    continue;
                }
                if let Some(listed) = self.quarantined_on(quarantine.listed, test)? {
                    // `quarantine` marks this note, among the sightings noted
                    // on a ticket, as main's quarantine at this sighting.
                    let payload = json!({ "test": test, "on": held.ticket, "quarantine": true });
                    self.append_event(listed, super::flakes::FLAKE_SIGHTED, &payload)?;
                    continue;
                }
                if !quarantine.filing {
                    continue;
                }
                if let Some(known) = self.flake_ticket_in(&repo, test)? {
                    if self.reopen_sighted(known, test, held.ticket)? {
                        continue;
                    }
                    let Some(close) = self.closed_not_quiet(known)? else {
                        self.note_sighting_in_close(known, test, held.ticket)?;
                        self.note_sighting_closed_into(known, test, held.ticket)?;
                        continue;
                    };
                    if self.sighted_after(seen, test, close.seq)? {
                        let mut ticket = ticket.clone();
                        ticket
                            .body
                            .push_str(&close.words(known, &self.date_of(close.at)));
                        again.push((test.clone(), ticket));
                    }
                } else if self.sighted(seen, test)? {
                    repeats.push((test.clone(), ticket.clone()));
                }
            }
            let mut created = self.file_each(held.ticket, filed, "test", &repeats)?;
            // Each closed ticket's test was filed before, which `file_each`
            // would skip; the newest filing is the one `flake_ticket` reads.
            for (test, new) in &again {
                created.push(self.file_one(held.ticket, filed, "test", test, new)?);
            }
            for (name, payload) in then {
                self.append_event(held.ticket, name, payload)?;
            }
            Ok(created)
        })
    }

    /// The ticket whose quarantine entry names `test`, when that ticket
    /// exists and is not closed.
    fn quarantined_on(
        &self,
        quarantined: &[(String, TicketId)],
        test: &str,
    ) -> Result<Option<TicketId>, StoreError> {
        for (listed, ticket) in quarantined {
            if listed != test {
                continue;
            }
            match self.ticket(*ticket) {
                Ok(row) if row.state != TicketState::Closed => return Ok(Some(*ticket)),
                Ok(_) | Err(StoreError::NoTicket(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    /// How `ticket` closed, when it is closed and its last close was not
    /// [`super::QUIET`]: its last `close.requested`'s reason, `fixed` for a
    /// ticket closed by its merge with none; and the close, its last
    /// `after_merge.done` or else its last `close.requested` (else its last
    /// event).
    fn closed_not_quiet(&self, ticket: TicketId) -> Result<Option<Close>, StoreError> {
        let row = self.ticket(ticket)?;
        if row.state != TicketState::Closed || self.closed_quiet(ticket)? {
            return Ok(None);
        }
        let events = self.newest_named(
            ticket,
            &[
                super::tickets::TICKET_CLOSED,
                "after_merge.done",
                "close.requested",
            ],
            i64::MAX,
        )?;
        let reason = events
            .iter()
            .find(|event| event.name == "close.requested")
            .and_then(|event| event.payload.get("reason").and_then(Value::as_str))
            .unwrap_or("fixed")
            .to_string();
        let ended = |name: &str| events.iter().find(|event| event.name == name);
        let fallback = if events.is_empty() {
            self.last_event_but(ticket, &[])?
        } else {
            None
        };
        let (seq, at) = ended(super::tickets::TICKET_CLOSED)
            .or_else(|| ended("after_merge.done"))
            .or_else(|| ended("close.requested"))
            .or(fallback.as_ref())
            .map_or((0, row.created_at), |event| (event.seq, event.at));
        let cause = self.newest_done(ticket, "diagnose")?.and_then(|handoff| {
            handoff
                .form
                .get("cause")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|cause| !cause.is_empty())
                .map(str::to_string)
        });
        Ok(Some(Close {
            reason,
            seq,
            at,
            cause,
        }))
    }

    /// Whether some record's event `name` after `seq` names `test` in its
    /// payload's `test`.
    fn sighted_after(&self, name: &str, test: &str, seq: i64) -> Result<bool, StoreError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM events
                 WHERE name = ?1 AND json_extract(payload, '$.test') = ?2 AND seq > ?3
                 LIMIT 1",
                params![name, test, seq],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }
}

/// The events that file a bug from a review finding or a flake sighting,
/// whose `ticket` field names the bug: the bugs [`Store::ask_triage`] reads.
const BUG_FILINGS: [&str; 3] = ["finding.filed", "sighting.filed", "flake.filed"];

/// The event on a bug's record of the one post that asked its triage role to
/// triage it (`docs/design/order.md`, section 7, Amendment 2026-12-10, O8): an
/// open bug filed by `finding.filed`, `sighting.filed` or `flake.filed`, in a
/// repo with a milestone, still had none 24 hours after it was filed, and
/// `yardd` sent note `post` about it to role `to`. `to` is the bug's repo's
/// triage role: its `[repos.<name>.import] triage` when set, else the repo's
/// `role` (`ParkRouting::repo_triage`, D-741-1, D-1064-1); `[console] triage`
/// keeps placing the owner's threads. Written once a bug.
pub const TRIAGE_ASKED: &str = "triage.asked";

/// How long a filed bug may go without a milestone before its triage role
/// is asked: 24 hours from its filing.
pub const TRIAGE_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

impl Store {
    /// Post once to its repo's triage role ([`super::ParkRouting::repo_triage`]:
    /// the repo's `import.triage`, else its `role`; D-741-1, D-1064-1) about each open bug the conductor filed
    /// from a review finding or a flake, in a repo with at least one
    /// milestone, that still has no milestone 24 hours after it was filed
    /// (`docs/design/order.md`, Amendment 2026-12-10, O8; D-531-1). The note
    /// goes from `yardd` to that role with the ticket set, and
    /// [`TRIAGE_ASKED`] on the bug's record keeps it from being sent again.
    /// Each bug is read again inside the transaction that posts, so a
    /// milestone or a close that lands first ends its wait. Returns the bugs
    /// asked about.
    pub fn ask_triage(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut asked = Vec::new();
        for id in self.untriaged_bugs(None)? {
            let repo = self.ticket(id)?.repo;
            if self.repo_access_only(&repo) {
                continue;
            }
            if self.ask_one(id, self.routing.repo_triage(&repo))? {
                asked.push(id);
            }
        }
        Ok(asked)
    }

    /// Post to `triage` about bug `id` and record it, if the bug still
    /// qualifies when the write transaction starts.
    fn ask_one(&self, id: TicketId, triage: &str) -> Result<bool, StoreError> {
        self.atomically(|| {
            if self.untriaged_bugs(Some(id))?.is_empty() {
                return Ok(false);
            }
            let ticket = self.ticket(id)?;
            let post = self.new_post(&super::NewPost {
                sender: super::YARDD.to_string(),
                addressee: Some(triage.to_string()),
                kind: super::PostKind::Post,
                ticket: Some(id),
                reply_to: None,
                body: triage_post(id, &ticket.title),
            })?;
            self.append_event(id, TRIAGE_ASKED, &json!({"to": triage, "post": post.id}))?;
            Ok(true)
        })
    }

    /// The open conductor-filed bugs of repos with a milestone that have none
    /// and have not been asked about, filed over a day ago; only `only` when
    /// it is given.
    fn untriaged_bugs(&self, only: Option<TicketId>) -> Result<Vec<TicketId>, StoreError> {
        let open = super::text(&TicketState::Open)?;
        let mut statement = self.conn.prepare(
            "SELECT t.id FROM tickets t
             WHERE t.state = ?1 AND t.kind = 'bug'
               AND (t.milestone IS NULL OR t.milestone = '')
               AND t.created_at <= ?2
               AND (?7 IS NULL OR t.id = ?7)
               AND EXISTS (SELECT 1 FROM milestones m WHERE m.repo = t.repo)
               AND EXISTS (SELECT 1 FROM events e
                           WHERE e.name IN (?3, ?4, ?5)
                             AND json_extract(e.payload, '$.ticket') = 't-' || t.id)
               AND NOT EXISTS (SELECT 1 FROM events e
                               WHERE e.ticket_id = t.id AND e.name = ?6)
             ORDER BY t.id",
        )?;
        let ids = statement
            .query_map(
                params![
                    open,
                    self.now().0 - TRIAGE_AFTER_MS,
                    BUG_FILINGS[0],
                    BUG_FILINGS[1],
                    BUG_FILINGS[2],
                    TRIAGE_ASKED,
                    only.map(|id| id.0)
                ],
                |row| row.get(0).map(TicketId),
            )?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }
}

/// The close of a host ticket that a sighting does not reopen.
struct Close {
    reason: String,
    /// The close's event; a sighting after it counts toward a new ticket.
    seq: i64,
    at: Timestamp,
    /// The cause its newest diagnosis recorded, when one did.
    cause: Option<String>,
}

impl Close {
    /// What the new ticket's body says of the closed one, `ticket`.
    fn words(&self, ticket: TicketId, day: &str) -> String {
        let mut words = format!(
            "\n\nSeen again after {ticket} closed as {} on {day}.",
            self.reason
        );
        if let Some(cause) = &self.cause {
            words.push_str(&format!(" Its cause: {cause}"));
        }
        words
    }
}

/// The post that asks the triage role to triage bug `id`: it names
/// `docs/design/order.md` section 7, "Every bug leaves triage with a
/// milestone", and lists the outcomes as that section's table gives them
/// (O11).
fn triage_post(id: TicketId, title: &str) -> String {
    format!(
        "{id} has no milestone 24 hours after the conductor filed it: {title}. \
         Triage it as order.md section 7, \"Every bug leaves triage with a milestone\", \
         asks. Real, in shared code or a flaky test, and it costs lanes now (it has cost \
         a ticket a review or fix round, failed a ticket's check, or held a lane): the \
         first milestone, at normal. Real, in shared code or a flaky test, and it has \
         cost no ticket yet: the repo's upkeep milestone, at low; in a repo with no \
         upkeep milestone, the first milestone. Real, and in one feature's code: that \
         feature's milestone, blocking each open ticket that builds on the code it \
         names. A duplicate, not reproducible on main, or not worth the change: close \
         it, with the reason in the close note."
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};

    #[test]
    fn closed_filing_evidence_ignores_unrelated_history() {
        let (mut store, _) = store();
        let id = ticket(&store, "closed", &[]).id;
        store.close_ticket(id).unwrap();
        let close = store
            .append_event(id, super::super::tickets::TICKET_CLOSED, &json!({}))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        let found = store.closed_not_quiet(id).unwrap().unwrap();
        assert_eq!(found.seq, close.seq);
        assert_eq!(found.reason, "fixed");
        assert!(operation.taken().event_rows < 10);
    }

    #[test]
    fn a_repeated_pre_fix_sighting_ignores_unrelated_history() {
        let (mut store, _) = store();
        let id = ticket(&store, "flake", &[]).id;
        let on = ticket(&store, "other", &[]).id;
        let commit = CommitSha("old".into());
        store.note_lacks_fix(id, "test", on, &commit).unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        store.note_lacks_fix(id, "test", on, &commit).unwrap();
        assert!(operation.taken().event_rows < 10);
        assert_eq!(store.events_named(id, &["flake.sighted"]).unwrap().len(), 1);
    }

    /// A bug filed from `filing` on another ticket's record, and a task in
    /// milestone `v1` so its repo has a milestone. Returns the bug.
    fn filed_bug(store: &Store, filing: &str) -> TicketId {
        filed_bug_in(store, filing, &new_ticket("", &[]).repo)
    }

    /// As `filed_bug`, in `repo`.
    fn filed_bug_in(store: &Store, filing: &str, repo: &str) -> TicketId {
        let from = ticket(store, "from", &[]).id;
        let mut planned = new_ticket("planned", &[]);
        planned.repo = repo.to_string();
        let other = store.new_ticket(&planned).unwrap().id;
        store.set_milestone(other, Some("v1")).unwrap();
        let mut new = new_ticket("Drops an item", &[]);
        new.repo = repo.to_string();
        new.kind = super::super::TicketKind::Bug;
        let bug = store.new_ticket(&new).unwrap().id;
        store
            .append_event(from, filing, &json!({"test": "a", "ticket": bug}))
            .unwrap();
        bug
    }

    const SURVEYOR: &str = "surveyor";

    const DAY: Duration = Duration::from_millis(TRIAGE_AFTER_MS as u64);

    /// Order O8 (`docs/design/order.md`, Amendment 2026-12-10).
    #[test]
    fn a_filed_bug_with_no_milestone_after_a_day_gets_one_post_to_triage() {
        for filing in ["flake.filed", "finding.filed", "sighting.filed"] {
            let (store, clock) = store();
            let bug = filed_bug(&store, filing);
            clock.advance(DAY - Duration::from_millis(1));
            assert_eq!(store.ask_triage().unwrap(), [], "{filing}");
            clock.advance(Duration::from_millis(1));
            assert_eq!(store.ask_triage().unwrap(), [bug], "{filing}");
            let asked: Vec<_> = store
                .events(bug)
                .unwrap()
                .into_iter()
                .filter(|event| event.name == TRIAGE_ASKED)
                .collect();
            let [asked] = asked.try_into().unwrap();
            assert_eq!(asked.payload["to"], "surveyor");
            let post = store.post(asked.payload["post"].as_i64().unwrap()).unwrap();
            assert_eq!(post.sender, "yardd");
            assert_eq!(post.addressee, "surveyor");
            assert_eq!(post.ticket, Some(bug));
            assert!(post.body.contains(&bug.to_string()), "{}", post.body);
            assert_eq!(post.body, triage_post(bug, "Drops an item"));
            // Never a second post for the same bug.
            clock.advance(DAY);
            assert_eq!(store.ask_triage().unwrap(), [], "{filing}");
        }
    }

    /// D-741-1: a bug's ask goes to its repo's `import.triage` role when the
    /// repo sets one, and to `[console] triage` when it does not.
    #[test]
    fn a_bugs_ask_goes_to_its_repos_triage_role_else_the_console_triage_role() {
        let (store, clock) = store();
        let mut routing = super::super::ParkRouting {
            triage: SURVEYOR.to_string(),
            ..Default::default()
        };
        routing
            .repo_triage
            .insert("example/yard".to_string(), "design".to_string());
        let store = store.with_routing(routing);
        let yard = filed_bug_in(&store, "flake.filed", "example/yard");
        let widgets = filed_bug_in(&store, "flake.filed", "example/widgets");
        clock.advance(DAY);
        assert_eq!(store.ask_triage().unwrap(), [yard, widgets]);
        for (bug, role) in [(yard, "design"), (widgets, SURVEYOR)] {
            let asked = store
                .events(bug)
                .unwrap()
                .into_iter()
                .find(|event| event.name == TRIAGE_ASKED)
                .unwrap();
            assert_eq!(asked.payload["to"], role, "{bug}");
            let post = store.post(asked.payload["post"].as_i64().unwrap()).unwrap();
            assert_eq!(post.addressee, role, "{bug}");
        }
    }

    /// Order O11 (`docs/design/order.md`, section 7): the post names the
    /// section and lists its table's outcomes, upkeep milestone included.
    #[test]
    fn the_triage_post_names_section_7_and_its_outcomes() {
        assert_eq!(
            triage_post(TicketId(7), "Drops an item"),
            "t-7 has no milestone 24 hours after the conductor filed it: Drops an item. \
             Triage it as order.md section 7, \"Every bug leaves triage with a milestone\", \
             asks. Real, in shared code or a flaky test, and it costs lanes now (it has \
             cost a ticket a review or fix round, failed a ticket's check, or held a \
             lane): the first milestone, at normal. Real, in shared code or a flaky test, \
             and it has cost no ticket yet: the repo's upkeep milestone, at low; in a repo \
             with no upkeep milestone, the first milestone. Real, and in one feature's \
             code: that feature's milestone, blocking each open ticket that builds on the \
             code it names. A duplicate, not reproducible on main, or not worth the \
             change: close it, with the reason in the close note."
        );
    }

    #[test]
    fn a_milestone_or_a_close_ends_the_wait_for_triage() {
        let (store, clock) = store();
        let set = filed_bug(&store, "flake.filed");
        let closed = filed_bug(&store, "finding.filed");
        store.set_milestone(set, Some("v1")).unwrap();
        store.close_ticket(closed).unwrap();
        clock.advance(DAY);
        assert_eq!(store.ask_triage().unwrap(), []);
    }

    /// The bug is read again where the post is written: a milestone set
    /// after the pass listed it, or a close, sends no reminder.
    #[test]
    fn a_milestone_or_close_landing_before_the_post_sends_no_reminder() {
        let (store, clock) = store();
        let set = filed_bug(&store, "flake.filed");
        let closed = filed_bug(&store, "finding.filed");
        clock.advance(DAY);
        assert_eq!(store.untriaged_bugs(None).unwrap(), [set, closed]);
        store.set_milestone(set, Some("v1")).unwrap();
        store.close_ticket(closed).unwrap();
        assert!(!store.ask_one(set, "flywheel").unwrap());
        assert!(!store.ask_one(closed, "flywheel").unwrap());
        for id in [set, closed] {
            assert!(
                store
                    .events(id)
                    .unwrap()
                    .iter()
                    .all(|event| event.name != TRIAGE_ASKED),
                "{id}"
            );
        }
    }

    #[test]
    fn triage_is_not_asked_about_a_bug_filed_by_hand_or_in_a_repo_with_no_milestones() {
        let (store, clock) = store();
        // By hand: no filing event names it.
        let mut new = new_ticket("Drops an item", &[]);
        new.kind = super::super::TicketKind::Bug;
        store.new_ticket(&new).unwrap();
        // Filed by the conductor, but its repo has no milestone.
        let from = ticket(&store, "from", &[]).id;
        new.repo = "example/gadgets".to_string();
        let bare = store.new_ticket(&new).unwrap().id;
        store
            .append_event(from, "flake.filed", &json!({"test": "a", "ticket": bare}))
            .unwrap();
        store.set_milestone(from, Some("v1")).unwrap();
        clock.advance(DAY);
        assert_eq!(store.ask_triage().unwrap(), []);
    }

    #[test]
    fn a_test_is_filed_once_across_records_and_the_rest_is_written_with_it() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        store.claim(two, "lane-b", lease).unwrap();
        let held = |ticket, holder| Held {
            ticket,
            holder,
            lease,
        };
        let file = |test: &str| (test.to_string(), new_ticket(&format!("Flaky: {test}"), &[]));
        let done = ("wait_ci.done".to_string(), json!({"commit": "c1"}));

        let first = store
            .file_once(
                held(one, "lane-a"),
                "flake.filed",
                &[file("a")],
                std::slice::from_ref(&done),
            )
            .unwrap();
        assert_eq!(first.len(), 1);
        assert!(store.sighted("flake.filed", "a").unwrap());
        let again = store
            .file_once(
                held(two, "lane-b"),
                "flake.filed",
                &[file("a"), file("b")],
                &[],
            )
            .unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(store.list_tickets().unwrap().len(), 4);
        let names: Vec<String> = store
            .events(one)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["flake.filed", "wait_ci.done"]);
    }

    #[test]
    fn a_flake_ticket_is_matched_by_its_filing_or_by_its_exact_hand_title() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease,
        };
        let filed = store
            .file_once(
                held,
                "flake.filed",
                &[("a".into(), new_ticket("Flaky: a", &[]))],
                &[],
            )
            .unwrap();
        let by_hand = ticket(&store, "Flaky test: b", &[]).id;
        ticket(&store, "Flaky test: b and more", &[]);

        assert_eq!(store.flake_ticket("a").unwrap(), Some(filed[0]));
        assert_eq!(store.flake_ticket("b").unwrap(), Some(by_hand));
        assert_eq!(store.flake_ticket("b and").unwrap(), None);
        assert_eq!(store.flake_ticket("c").unwrap(), None);
    }

    #[test]
    fn a_sighting_of_a_test_with_a_ticket_files_none_and_opens_a_quiet_close() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease,
        };
        let by_hand = ticket(&store, "Flaky test: a", &[]).id;
        let quiet = json!({"reason": crate::store::flakes::QUIET, "by": "yardd"});
        store
            .append_event(by_hand, "close.requested", &quiet)
            .unwrap();
        store.close_ticket(by_hand).unwrap();
        let file = [("a".to_string(), new_ticket("Flaky test: a", &[]))];
        let seen = |commit: &str| {
            [(
                "flake.seen".to_string(),
                json!({"test": "a", "commit": commit}),
            )]
        };

        for commit in ["c1", "c2"] {
            let created = store
                .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen(commit))
                .unwrap();
            assert!(created.is_empty());
        }

        assert_eq!(store.ticket(by_hand).unwrap().state, TicketState::Open);
        assert_eq!(store.flake_sightings("a").unwrap(), 2);
        assert_eq!(store.open_flake_ticket("a").unwrap(), Some(by_hand));
    }

    /// A sighting while a quiet close is under way opens nothing yet: the
    /// close finishes, and the ticket opens again (move.md, section 4a).
    #[test]
    fn a_sighting_during_a_quiet_close_opens_the_ticket_once_the_close_finishes() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease,
        };
        let by_hand = ticket(&store, "Flaky test: a", &[]).id;
        let quiet = json!({"reason": crate::store::flakes::QUIET, "by": "yardd"});
        store
            .append_event(by_hand, "close.requested", &quiet)
            .unwrap();
        let file = [("a".to_string(), new_ticket("Flaky test: a", &[]))];
        let seen = [(
            "flake.seen".to_string(),
            json!({"test": "a", "commit": "c1"}),
        )];

        store
            .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
            .unwrap();
        assert_eq!(store.ticket(by_hand).unwrap().state, TicketState::Open);
        store.close_ticket(by_hand).unwrap();

        assert_eq!(store.ticket(by_hand).unwrap().state, TicketState::Open);
        let names: Vec<_> = store
            .events(by_hand)
            .unwrap()
            .into_iter()
            .map(|event| event.name)
            .collect();
        assert!(names.contains(&"ticket.reopened".to_string()), "{names:?}");
    }

    /// A close nobody sighted a flake during stays closed.
    #[test]
    fn a_quiet_close_with_no_sighting_in_it_stays_closed() {
        let (store, _) = store();
        let by_hand = ticket(&store, "Flaky test: a", &[]).id;
        let quiet = json!({"reason": crate::store::flakes::QUIET, "by": "yardd"});
        store
            .append_event(by_hand, "close.requested", &quiet)
            .unwrap();
        store.close_ticket(by_hand).unwrap();
        assert_eq!(store.ticket(by_hand).unwrap().state, TicketState::Closed);
    }

    /// Files `a`'s flake ticket on its second sighting and returns it, with
    /// a pass that sights `a` under the claim of `one` and returns what it
    /// filed.
    fn filed_flake(store: &Store) -> (TicketId, impl Fn(&str) -> Vec<TicketId> + '_) {
        let lease = Duration::from_secs(60);
        let one = ticket(store, "one", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        let sight = move |commit: &str| {
            let held = Held {
                ticket: one,
                holder: "lane-a",
                lease,
            };
            let file = [("a".to_string(), new_ticket("Flaky test: a", &[]))];
            let seen = [(
                "flake.seen".to_string(),
                json!({"test": "a", "commit": commit}),
            )];
            store
                .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
                .unwrap()
        };
        assert!(sight("c1").is_empty());
        let filed = sight("c2");
        assert_eq!(filed.len(), 1);
        (filed[0], sight)
    }

    #[test]
    fn reclosed_flake_retains_the_previous_merge_except_for_quiet() {
        let (store, _) = store();
        let (fixed, _) = filed_flake(&store);
        let repo = store.ticket(fixed).unwrap().repo;
        store
            .append_event(fixed, "merge.done", &json!({"pr": 42, "commit": "fix"}))
            .unwrap();
        store.close_ticket(fixed).unwrap();
        store.reopen_sighted(fixed, "a", fixed).unwrap();
        assert_eq!(store.merged_fix(&repo, "a").unwrap(), None);
        store
            .append_event(fixed, "close.requested", &json!({"reason": "fixed"}))
            .unwrap();
        let expected = Some((fixed, crate::values::ids::CommitSha("fix".to_string())));
        assert_eq!(store.merged_fix(&repo, "a").unwrap(), expected);
        store.close_ticket(fixed).unwrap();
        assert_eq!(store.merged_fix(&repo, "a").unwrap(), expected);
        store.reopen_sighted(fixed, "a", fixed).unwrap();
        store
            .append_event(fixed, "merge.done", &json!({"pr": 43, "commit": "new-fix"}))
            .unwrap();
        assert_eq!(
            store.merged_fix(&repo, "a").unwrap(),
            Some((fixed, crate::values::ids::CommitSha("new-fix".to_string())))
        );
        store
            .append_event(fixed, "close.requested", &json!({"reason": "quiet"}))
            .unwrap();
        store.close_ticket(fixed).unwrap();
        assert_eq!(store.merged_fix(&repo, "a").unwrap(), None);
    }

    #[test]
    fn reclosed_flake_reopening_names_previous_fix() {
        let (store, _) = store();
        let (fixed, _) = filed_flake(&store);
        store
            .append_event(fixed, "merge.done", &json!({"pr": 42, "commit": "fix"}))
            .unwrap();
        store.close_ticket(fixed).unwrap();
        store.reopen_sighted(fixed, "a", fixed).unwrap();
        store
            .append_event(fixed, "close.requested", &json!({"reason": "fixed"}))
            .unwrap();
        store.close_ticket(fixed).unwrap();
        store.reopen_sighted(fixed, "a", fixed).unwrap();
        let (payload, note) = reopened(&store, fixed);
        assert_eq!(payload["fix"], json!(42));
        assert!(note.contains("PR #42"));

        store
            .append_event(fixed, "close.requested", &json!({"reason": "quiet"}))
            .unwrap();
        store.close_ticket(fixed).unwrap();
        store.reopen_sighted(fixed, "a", fixed).unwrap();
        let (payload, note) = reopened(&store, fixed);
        assert_eq!(payload["reason"], json!("quiet"));
        assert_eq!(payload["fix"], Value::Null);
        assert_eq!(
            note,
            format!(
                "Reopened: its test failed again\n\nTest: a, failed on {fixed}\n\
                 Closed as quiet. It starts again at diagnose."
            )
        );
    }

    /// The `ticket.reopened` of `ticket` and the note yard posted on it.
    fn reopened(store: &Store, ticket: TicketId) -> (Value, String) {
        let events = store.events(ticket).unwrap();
        let event = events
            .iter()
            .rfind(|e| e.name == "ticket.reopened")
            .expect("reopened");
        let posts = store.posts_after(0).unwrap();
        let note = posts
            .iter()
            .rfind(|post| post.ticket == Some(ticket))
            .expect("a note");
        assert_eq!(
            (note.sender.as_str(), note.addressee.as_str()),
            ("yardd", "flywheel")
        );
        (event.payload.clone(), note.body.clone())
    }

    /// A flake ticket closed as fixed, its fix merged, opens again on the
    /// next sighting instead of a new ticket being filed: its reopening and
    /// a note name the new failure and the merged fix (D-1213-1).
    #[test]
    fn a_sighting_after_a_fixed_close_reopens_the_ticket_naming_the_merged_fix() {
        let (store, _) = store();
        let (old, sight) = filed_flake(&store);
        store
            .append_event(old, "merge.done", &json!({"pr": 42}))
            .unwrap();
        store
            .append_event(old, "after_merge.done", &json!({}))
            .unwrap();
        store.close_ticket(old).unwrap();
        let line = &store.flake_list(Timestamp(0)).unwrap()[0];
        assert_eq!((line.ticket, line.closed), (Some(old), true));

        assert!(sight("c3").is_empty());

        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, note) = reopened(&store, old);
        let on = payload["on"].clone();
        assert_eq!(
            payload,
            json!({"by": "yardd", "test": "a", "on": on, "reason": "fixed", "fix": 42})
        );
        assert_ne!(on, json!(old));
        let on = on.as_str().unwrap();
        assert_eq!(
            note,
            format!(
                "Reopened: its test failed again\n\nTest: a, failed on {on}\n\
                 Closed as fixed after its fix, PR #42, merged. It starts again at diagnose."
            )
        );
        assert_eq!(store.open_flake_ticket("a").unwrap(), Some(old));
        let line = &store.flake_list(Timestamp(0)).unwrap()[0];
        assert_eq!((line.ticket, line.closed), (Some(old), false));
        assert!(sight("c4").is_empty());
    }

    /// Every close reason reopens: a duplicate close and a hand close with
    /// no close event of its own (`fixed`, no fix) both open the ticket on
    /// the first sighting after them.
    #[test]
    fn a_sighting_after_any_close_reopens_the_flake_ticket() {
        let (store, _) = store();
        let (old, sight) = filed_flake(&store);
        let duplicate = json!({"reason": "duplicate", "by": "surveyor"});
        store
            .append_event(old, "close.requested", &duplicate)
            .unwrap();
        store.close_ticket(old).unwrap();

        assert!(sight("c3").is_empty());
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, note) = reopened(&store, old);
        assert_eq!(
            (&payload["reason"], &payload["fix"]),
            (&json!("duplicate"), &Value::Null)
        );
        assert!(
            note.ends_with(
                "\nClosed. It starts again at diagnose.\n\n\
                 Note from the earlier close:\nduplicate"
            ),
            "{note}"
        );

        store.close_ticket(old).unwrap();
        assert!(sight("c4").is_empty());
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, _) = reopened(&store, old);
        assert_eq!(payload["reason"], json!("fixed"));
        let reopens = store.events(old).unwrap();
        let reopens = reopens.iter().filter(|e| e.name == "ticket.reopened");
        assert_eq!(reopens.count(), 2);
    }

    /// A hand-filed flake ticket for test `a` in `repo`, closed as fixed.
    fn closed_hand_flake(store: &Store, repo: &str) -> TicketId {
        let mut new = new_ticket("Flaky test: a", &[]);
        new.repo = repo.to_string();
        let id = store.new_ticket(&new).unwrap().id;
        store.close_ticket(id).unwrap();
        id
    }

    /// Two repos each have a closed flake ticket for a test of the same
    /// name, the other repo's the newer: a sighting, and a failed rerun, in
    /// one repo reopen that repo's ticket and leave the other closed
    /// (F-5390, F-5400, F-5391).
    #[test]
    fn a_recurring_flake_reopens_its_own_repos_ticket_only() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        let mut elsewhere = new_ticket("elsewhere", &[]);
        elsewhere.repo = "example/gadgets".to_string();
        let two = store.new_ticket(&elsewhere).unwrap().id;
        let here = closed_hand_flake(&store, &one_repo(&store, one));
        let there = closed_hand_flake(&store, "example/gadgets");
        assert_eq!(store.flake_ticket("a").unwrap(), Some(there));
        assert_eq!(
            store.flake_ticket_in(&one_repo(&store, one), "a").unwrap(),
            Some(here)
        );
        store.claim(one, "lane-a", lease).unwrap();
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease,
        };
        let file = [("a".to_string(), new_ticket("Flaky test: a", &[]))];
        let seen = [(
            "flake.seen".to_string(),
            json!({"test": "a", "commit": "c1"}),
        )];

        store
            .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
            .unwrap();

        assert_eq!(store.ticket(here).unwrap().state, TicketState::Open);
        assert_eq!(store.ticket(there).unwrap().state, TicketState::Closed);
        assert_eq!(
            store.open_flake_ticket_in("example/gadgets", "a").unwrap(),
            None
        );

        store.close_ticket(here).unwrap();
        let opened = store.reopen_failed_flakes(one, &["a".to_string()]).unwrap();
        assert_eq!(opened, [here]);
        assert_eq!(store.ticket(there).unwrap().state, TicketState::Closed);
        let opened = store.reopen_failed_flakes(two, &["a".to_string()]).unwrap();
        assert_eq!(opened, [there]);
        assert_eq!(store.ticket(there).unwrap().state, TicketState::Open);
    }

    /// The posts that ask a role whether to reopen `ticket`.
    fn asks(store: &Store, ticket: TicketId) -> Vec<String> {
        store
            .posts_after(0)
            .unwrap()
            .into_iter()
            .filter(|post| post.ticket == Some(ticket) && post.body.contains("reopen it if"))
            .map(|post| post.body)
            .collect()
    }

    /// Notes `a` as failed on `on`, excepted from reopening.
    fn except(store: &Store, on: TicketId) {
        let failed = ["a".to_string()];
        let commit = crate::values::ids::CommitSha("c9".to_string());
        let opened = store
            .reopen_failed_flakes_with_lacks(on, &failed, &commit, &[], &failed)
            .unwrap();
        assert!(opened.is_empty());
    }

    /// A branch's own repeated failure is noted once for each ticket; the
    /// second ticket asks the role once, and a close starts the count again
    /// (D-1520-1).
    #[test]
    fn excepted_failures_ask_the_role_once_for_each_close() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let [first, second, third] = ["two", "three", "four"].map(|t| ticket(&store, t, &[]).id);
        store.close_ticket(old).unwrap();
        let noted = || {
            let events = store.events(old).unwrap();
            events
                .iter()
                .filter(|e| e.payload["excepted"] == true)
                .count()
        };

        except(&store, first);
        except(&store, first);
        assert_eq!((noted(), asks(&store, old).len()), (1, 0));
        except(&store, second);
        except(&store, third);
        assert_eq!(noted(), 3);
        assert_eq!(
            asks(&store, old),
            [format!(
                "a failed on {first} and {second} since {old} closed; reopen it if neither \
                 change explains it\n\nyard ticket reopen {old} --by flywheel"
            )]
        );
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);

        store.reopen_by_hand(old, "flywheel").unwrap();
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, _) = reopened(&store, old);
        assert_eq!(payload["by"], json!("flywheel"));
        assert_eq!(payload["on"], json!(third));
        assert!(store.reopen_by_hand(old, "flywheel").is_err(), "it is open");

        store.close_ticket(old).unwrap();
        assert!(
            store.reopen_by_hand(old, "flywheel").is_err(),
            "nothing noted since this close"
        );
        except(&store, first);
        assert_eq!(asks(&store, old).len(), 1);
        except(&store, second);
        assert_eq!(asks(&store, old).len(), 2);
    }

    /// The repo of `ticket`.
    fn one_repo(store: &Store, ticket: TicketId) -> String {
        store.ticket(ticket).unwrap().repo
    }

    /// A known flake that fails its rerun too comes as a `wait_ci.failed`
    /// name, in the spelling the verdict writes: it reopens the closed flake
    /// ticket with the note naming the failure and the merged fix, once
    /// (F-5391, F-5401, F-5392).
    #[test]
    fn a_known_flake_failing_its_rerun_reopens_its_closed_ticket() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let on = ticket(&store, "failing", &[]).id;
        store
            .append_event(old, "merge.done", &json!({"pr": 7}))
            .unwrap();
        store
            .append_event(old, "after_merge.done", &json!({}))
            .unwrap();
        store.close_ticket(old).unwrap();

        let failed = ["CI/test: yard a (fixes_main target)".to_string()];
        assert_eq!(store.reopen_failed_flakes(on, &failed).unwrap(), [old]);

        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, note) = reopened(&store, old);
        assert_eq!(
            payload,
            json!({"by": "yardd", "test": "a", "on": on, "reason": "fixed", "fix": 7})
        );
        assert!(note.contains(&format!("failed on {on}")), "{note}");
        assert!(note.contains("PR #7"), "{note}");
        assert!(store.reopen_failed_flakes(on, &failed).unwrap().is_empty());
        let events = store.events(old).unwrap();
        let reopens = events.iter().filter(|e| e.name == "ticket.reopened");
        assert_eq!(reopens.count(), 1);
    }

    #[test]
    fn a_pre_fix_sighting_during_close_does_not_reopen() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let on = ticket(&store, "failing", &[]).id;
        store.append_event(old, "placed", &json!({})).unwrap();
        store
            .close_or_request(
                old,
                None,
                "close.requested",
                &json!({"reason":"fixed", "by":"surveyor"}),
                || Ok(()),
            )
            .unwrap();
        store
            .note_lacks_fix(old, "a", on, &CommitSha("old".into()))
            .unwrap();
        store.close_ticket(old).unwrap();
        assert!(!store.reopen_if_sighted_in_close(old).unwrap());
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);
    }

    #[test]
    fn a_passed_rerun_on_a_pre_fix_head_records_without_reopening_or_filing() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        store.close_ticket(old).unwrap();
        let on = ticket(&store, "failing", &[]).id;
        let lease = Duration::from_secs(60);
        store.claim(on, "lane-a", lease).unwrap();
        let held = Held {
            ticket: on,
            holder: "lane-a",
            lease,
        };
        let file = [("a".to_string(), new_ticket("Flaky test: a", &[]))];
        let commit = CommitSha("old".into());
        let seen = [(
            "flake.seen".to_string(),
            json!({"test":"a", "commit":"old"}),
        )];
        for _ in 0..2 {
            assert!(
                store
                    .file_seen_with_lacks(
                        held,
                        "flake.seen",
                        "flake.filed",
                        &file,
                        Quarantine {
                            listed: &[],
                            filing: true
                        },
                        &seen,
                        &commit,
                        &["a".into()]
                    )
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);
        assert_eq!(
            store
                .events(old)
                .unwrap()
                .iter()
                .filter(|e| e.name == "flake.sighted")
                .count(),
            1
        );
    }

    /// A flake that fails again while a close that is not quiet is under
    /// way: the close finishes, and the ticket opens again (F-5402).
    #[test]
    fn a_sighting_during_a_non_quiet_close_opens_the_ticket_once_it_finishes() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let on = ticket(&store, "failing", &[]).id;
        store.append_event(old, "placed", &json!({})).unwrap();
        let close = json!({"reason": "duplicate", "by": "surveyor"});
        store
            .close_or_request(old, None, "close.requested", &close, || Ok(()))
            .unwrap();
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);

        assert!(
            store
                .reopen_failed_flakes(on, &["a".to_string()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        store.close_ticket(old).unwrap();

        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        let (payload, note) = reopened(&store, old);
        assert_eq!(payload["reason"], json!("duplicate"));
        assert!(note.contains(&format!("failed on {on}")), "{note}");
    }

    /// `old` closed into `into` by `yard ticket close --into`.
    fn close_into(store: &Store, old: TicketId, into: TicketId) -> Result<(), StoreError> {
        let close = json!({"reason": "duplicate of the open one", "by": "surveyor"});
        store
            .close_or_request(old, Some(into), "close.requested", &close, || Ok(()))
            .map(|_| ())
    }

    /// A flake ticket closed into an open ticket hands its test over: later
    /// sightings file nothing and are noted on the target, and once the
    /// target closes a sighting reopens the target.
    #[test]
    fn a_flake_ticket_closed_into_an_open_one_is_tracked_there() {
        let (store, _) = store();
        let (old, sight) = filed_flake(&store);
        let target = ticket(&store, "Each read is drawn", &[]).id;

        close_into(&store, old, target).unwrap();

        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);
        let asked = store.events(old).unwrap();
        let asked = asked.iter().find(|e| e.name == "close.requested").unwrap();
        assert_eq!(asked.payload["into"], json!(target));
        assert_eq!(store.flake_ticket("a").unwrap(), Some(target));
        assert!(sight("c3").is_empty());
        assert!(sight("c4").is_empty());
        let noted = store.events(target).unwrap();
        let noted: Vec<_> = noted.iter().filter(|e| e.name == "flake.sighted").collect();
        assert_eq!(noted.len(), 2);
        // The note names the ticket the test failed on, not the target.
        let on = noted[0].payload["on"].clone();
        assert_eq!(noted[0].payload, json!({"test": "a", "on": on}));
        assert!(on != json!(old) && on != json!(target), "{on}");
        let line = &store.flake_list(Timestamp(0)).unwrap()[0];
        assert_eq!((line.ticket, line.closed), (Some(target), false));

        // The target closes as fixed: the test follows that close.
        let fixed = json!({"reason": "fixed", "by": "surveyor"});
        store
            .close_or_request(target, None, "close.requested", &fixed, || Ok(()))
            .unwrap();
        assert!(sight("c5").is_empty());
        assert_eq!(store.ticket(target).unwrap().state, TicketState::Open);
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);
        let (payload, _) = reopened(&store, target);
        assert_eq!(payload["reason"], json!("fixed"));
    }

    #[test]
    fn merged_fix_does_not_reopen_for_sighting_before_merge() {
        let (store, _) = store();
        let (old, sight) = filed_flake(&store);
        let target = ticket(&store, "fix the flakes", &[]).id;
        close_into(&store, old, target).unwrap();
        assert!(sight("c3").is_empty());
        assert!(
            store
                .events(target)
                .unwrap()
                .iter()
                .any(|e| e.name == "flake.sighted")
        );
        store
            .append_event(target, "merge.done", &json!({"pr": 42}))
            .unwrap();
        store
            .append_event(target, "after_merge.done", &json!({}))
            .unwrap();
        store.close_ticket(target).unwrap();
        assert_eq!(store.ticket(target).unwrap().state, TicketState::Closed);
    }

    #[test]
    fn sightings_after_merge_reopen_unless_they_lack_the_fix() {
        for lacks_fix in [false, true] {
            let (store, _) = store();
            let (old, _) = filed_flake(&store);
            let on = ticket(&store, "failing", &[]).id;
            store
                .append_event(old, "merge.done", &json!({"pr": 42}))
                .unwrap();
            if lacks_fix {
                store
                    .note_lacks_fix(old, "a", on, &CommitSha("old".into()))
                    .unwrap();
            } else {
                store
                    .append_event(old, "flake.sighted", &json!({"test": "a", "on": on}))
                    .unwrap();
            }
            store
                .append_event(old, "after_merge.done", &json!({}))
                .unwrap();
            store.close_ticket(old).unwrap();
            assert_eq!(
                store.ticket(old).unwrap().state,
                if lacks_fix {
                    TicketState::Closed
                } else {
                    TicketState::Open
                }
            );
        }
    }

    #[test]
    fn close_start_is_not_moved_by_a_later_merge_or_request() {
        for merge_first in [true, false] {
            let (store, _) = store();
            let (old, _) = filed_flake(&store);
            let on = ticket(&store, "failing", &[]).id;
            let merge = ("merge.done", json!({"pr": 42}));
            let request = (
                "close.requested",
                json!({"reason": "fixed", "by": "surveyor"}),
            );
            let (first, second) = if merge_first {
                (merge, request)
            } else {
                (request, merge)
            };
            store.append_event(old, first.0, &first.1).unwrap();
            store
                .append_event(old, "flake.sighted", &json!({"test": "a", "on": on}))
                .unwrap();
            store.append_event(old, second.0, &second.1).unwrap();
            store.close_ticket(old).unwrap();
            assert_eq!(
                store.ticket(old).unwrap().state,
                TicketState::Open,
                "merge_first={merge_first}"
            );
        }
    }

    #[test]
    fn a_sighting_before_reopening_does_not_reopen_a_later_close() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let on = ticket(&store, "failing", &[]).id;
        store
            .append_event(
                old,
                "close.requested",
                &json!({"reason": "fixed", "by": "surveyor"}),
            )
            .unwrap();
        store
            .append_event(old, "flake.sighted", &json!({"test": "a", "on": on}))
            .unwrap();
        store.close_ticket(old).unwrap();
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        store.close_ticket(old).unwrap();
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Closed);
    }

    /// A close still under way, asked again `--into` another ticket, moves
    /// the test to the newer target.
    #[test]
    fn a_repeated_close_into_another_ticket_moves_the_test_to_it() {
        let (store, _) = store();
        let (old, sight) = filed_flake(&store);
        let first = ticket(&store, "first", &[]).id;
        let second = ticket(&store, "second", &[]).id;
        // Placed on a host: its close is asked for, not done at once.
        store.append_event(old, "placed", &json!({})).unwrap();

        close_into(&store, old, first).unwrap();
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        assert_eq!(store.flake_ticket("a").unwrap(), Some(first));
        close_into(&store, old, second).unwrap();

        assert_eq!(store.flake_ticket("a").unwrap(), Some(second));
        assert!(sight("c3").is_empty());
        let on = |t| {
            let events = store.events(t).unwrap();
            events.iter().filter(|e| e.name == "flake.sighted").count()
        };
        assert_eq!((on(first), on(second)), (0, 1));
    }

    /// `--into` refuses the ticket itself, a closed target and a target of
    /// another repo, and writes nothing then.
    #[test]
    fn a_close_into_refuses_itself_a_closed_ticket_and_another_repo() {
        let (store, _) = store();
        let (old, _) = filed_flake(&store);
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        let mut elsewhere = new_ticket("elsewhere", &[]);
        elsewhere.repo = "example/gadgets".to_string();
        let elsewhere = store.new_ticket(&elsewhere).unwrap().id;

        for (into, says) in [
            (old, "cannot close into itself"),
            (closed, "is closed"),
            (elsewhere, "is of repo example/gadgets"),
        ] {
            let error = close_into(&store, old, into).unwrap_err();
            assert!(error.to_string().contains(says), "{error}");
        }
        assert_eq!(store.ticket(old).unwrap().state, TicketState::Open);
        assert_eq!(store.flake_ticket("a").unwrap(), Some(old));
        let names: Vec<_> = store
            .events(old)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(
            !names.iter().any(|name| name == "close.requested"),
            "{names:?}"
        );
    }

    #[test]
    fn the_flake_list_counts_each_hosts_recent_sightings_most_first() {
        let (store, clock) = store();
        let one = ticket(&store, "one", &[]).id;
        let seen = |test: &str, host: Option<&str>| {
            let mut payload = json!({"test": test, "commit": "c1"});
            if let Some(host) = host {
                payload["host"] = json!(host);
                payload["source"] = json!("local");
            }
            store.append_event(one, "flake.seen", &payload).unwrap();
        };
        seen("old", None);
        let since = Timestamp(store.now().0 + 1);
        clock.advance(Duration::from_secs(5));
        seen("a", Some("box"));
        seen("b", Some("box"));
        seen("b", Some("mac"));
        seen("b", None);
        let hand = ticket(&store, "Flaky test: b", &[]).id;

        let lines = store.flake_list(since).unwrap();

        let tests: Vec<_> = lines.iter().map(|line| line.test.as_str()).collect();
        assert_eq!(tests, ["b", "a", "old"]);
        assert_eq!(lines[0].ticket, Some(hand));
        assert_eq!(
            lines[0].hosts,
            [("box".into(), 1), ("ci".into(), 1), ("mac".into(), 1)]
        );
        assert_eq!((lines[0].total, lines[2].total), (3, 1));
        assert!(lines[2].hosts.is_empty());
        assert_eq!(lines[1].ticket, None);
    }

    #[test]
    fn of_two_first_sightings_of_one_test_the_later_files_one_ticket() {
        let (store, _) = store();
        let lease = Duration::from_secs(60);
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        store.claim(one, "lane-a", lease).unwrap();
        store.claim(two, "lane-b", lease).unwrap();
        let held = |ticket, holder| Held {
            ticket,
            holder,
            lease,
        };
        let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
        let seen = |commit: &str| {
            [(
                "flake.seen".to_string(),
                json!({"test": "a", "commit": commit}),
            )]
        };

        // Each ticket's pass decided nothing before its transaction: the
        // sighting is read inside it.
        let first = store
            .file_seen_before(
                held(one, "lane-a"),
                "flake.seen",
                "flake.filed",
                &file,
                &seen("c1"),
            )
            .unwrap();
        let second = store
            .file_seen_before(
                held(two, "lane-b"),
                "flake.seen",
                "flake.filed",
                &file,
                &seen("c2"),
            )
            .unwrap();

        assert!(first.is_empty());
        assert_eq!(second.len(), 1);
        let flakes = store.list_tickets().unwrap();
        let flakes = flakes.iter().filter(|t| t.title == "Flaky: a");
        assert_eq!(flakes.count(), 1);
    }

    /// The earlier sighting is committed after the later pass has started
    /// and before it holds the write lock. A sighting read before the
    /// transaction misses it and files nothing; one read inside it files.
    /// The later pass's wait for the lock is the sync point, so no sleep
    /// orders the two.
    #[test]
    fn a_sighting_committed_while_the_later_pass_waits_for_the_lock_is_seen() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};

        use crate::values::clock::SystemClock;

        static WAITING: AtomicBool = AtomicBool::new(false);
        let path = crate::store::testing::temp_path("filings-race.db");
        let _ = std::fs::remove_file(&path);
        let earlier = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let one = ticket(&earlier, "one", &[]).id;
        let two = ticket(&earlier, "two", &[]).id;
        let lease = Duration::from_secs(60);

        let (claimed, claimed_rx) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let later = std::thread::spawn({
            let path = path.clone();
            move || {
                let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
                store.claim(two, "lane-b", lease).unwrap();
                claimed.send(()).unwrap();
                go_rx.recv().unwrap();
                store
                    .conn
                    .busy_handler(Some(|_| {
                        WAITING.store(true, Ordering::SeqCst);
                        std::thread::yield_now();
                        true
                    }))
                    .unwrap();
                let held = Held {
                    ticket: two,
                    holder: "lane-b",
                    lease,
                };
                let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
                let seen = [(
                    "flake.seen".to_string(),
                    json!({"test": "a", "commit": "c2"}),
                )];
                store
                    .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
                    .unwrap()
            }
        });

        claimed_rx.recv().unwrap();
        earlier.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let payload = json!({"test": "a", "commit": "c1"});
        earlier.append_event(one, "flake.seen", &payload).unwrap();
        go.send(()).unwrap();
        while !WAITING.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        earlier.conn.execute_batch("COMMIT").unwrap();

        let created = later.join().unwrap();
        assert_eq!(created.len(), 1);
        drop(earlier);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn nothing_is_filed_under_a_lost_claim() {
        let (store, _) = store();
        let one = ticket(&store, "one", &[]).id;
        let held = Held {
            ticket: one,
            holder: "lane-a",
            lease: Duration::from_secs(60),
        };
        let file = [("a".to_string(), new_ticket("Flaky: a", &[]))];
        assert!(matches!(
            store.file_once(held, "flake.filed", &file, &[]),
            Err(StoreError::ClaimLost { .. })
        ));
        assert_eq!(store.list_tickets().unwrap().len(), 1);
    }
}
