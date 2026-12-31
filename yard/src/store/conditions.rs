//! Wait conditions (`docs/design/parks.md`, section 1; D-148-1): a thing
//! that clears by itself and holds tickets while it lasts. One record per
//! condition, not per ticket; each ticket that waits on it is a holder. Its
//! alert and the note that clears it are `yardd`'s posts to the role that
//! can act, named by `[alerts]` (`values::routing::Alerts::condition`).
//!
//! | Name | Waits on | Reaches |
//! |---|---|---|
//! | `github` | GitHub not answering | `[alerts] github` |
//! | `github:<repo>` | GitHub not answering for the repo | `[alerts] github_repo` |
//! | `host:<name>` | the host's worker not connected | no alert: worker.md's host alert covers it (D-341-1) |
//! | `host:<name>:disk` | the host's disk under its floor, with work waiting | `[alerts] host` |
//! | `host:<name>:memory` | the host's memory under its floor, with work waiting | `[alerts] host` |
//! | `host:<name>:harness` | a ticket marked for the host whose step has no harness entry the host can run (D-164-1) | `[alerts] host` |
//! | `host:<name>:placement` | recurring machine-fault parks hold new placement; worker.md section 6 | `[alerts] host` |
//! | `main:<repo>` | the repo's main red | `[alerts] main` |
//! | `release:<repo>` | the repo's newest counting release run red (order.md, Amendment 2026-12-09) | `[alerts] release` |
//! | `workflow:<repo>:<workflow>:<run>.<attempt>` | that red run of a listed workflow (order.md, "A failed listed workflow starts the repo's role") | `[alerts] workflow_failed` |
//! | `ci:<repo>` | a ticket's head checks past `[waits] ci_minutes` | `[alerts] ci` |
//! | `ci-queued:<repo>` | a required check queued past `ci_minutes` | `[alerts] ci_queued` |
//! | `quota:<step>` | no entry of the step's model list may run on quota | `[alerts] quota` |
//! | `stall:<ticket>` | the claimed ticket, or its open PR, with no event for 45 minutes (nor a head check seen running in them): the watch (pipeline.md, "The watch"; D-1148-1) | `[alerts] stall`, unset: the role of the ticket's repo |
//! | `churn:<ticket>` | repeated parks other than workflow edits or a park held by the alert's sole role, 3 main merges or repairs since its last green head, or a test failing on three successive heads | `[alerts] churn`, unset: the same |
//! | `build-blockage:<host>` | the same commands fill the host's build slots for two hours | the chief, or `[alerts] idle` when no chief is configured |
//! | `idle:<host>` | the host with free lanes while placeable tickets have waited 10 minutes | `[alerts] idle` |
//! | `session-log:<role>` | ended sessions missing a whole log after 15 minutes, within 24 hours | `[alerts] yardd`, else `[alerts] host` |
//! | `yardd:memory`, `yardd:cpu` | `yardd`'s own process over its limit for 6 samples in a row; no ticket (`store::yardd_samples`) | `[alerts] yardd`, else `[alerts] host` |
//! | `fit:<step>` | a ready ticket no host can run every step of: `<step>` is the earliest step any host cannot run, and each host is named with its own first such step (models.md M6) | `[alerts] fit`, else `[alerts] host` |
//!
//! A `release:` and a `workflow:` alert are not batched: each starts its
//! role's activation as it is written. A `workflow:` condition holds no
//! ticket and `store::workflow_alerts` opens and closes it.
//!
//! The watch's three hold no ticket: `dispatcher::watch` opens and closes
//! them on what it reads each pass, so a parked holder cannot close one.
//!
//! Each alert to a role is the root of a topic, which `yardd` closes with
//! the clearing line when the condition ends (console-api.md Amendment 15).
//! `github:<repo>` and `ci-queued:<repo>` are two of Amendment 15's five
//! alerts, and reach the owner by its rules.
//!
//! A row from before roles were stored has none; its `ci:<repo>` key is the
//! GitHub outage, read as `github:<repo>`. No migration rewrites it.

use rusqlite::{OptionalExtension, params};

use super::alerts::{AlertKind, Raise};
use super::cards::{Card, github_card, queued_card, wait_cleared};
use super::posts::{NewPost, OWNER, PostKind};
use super::{Store, StoreError};
use crate::values::authority::RepoOf;
use crate::values::ids::{TicketId, Tier, Timestamp};
use crate::values::runner::JobKind;

/// An open wait condition, as `yard status` and a brief show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCondition {
    pub name: String,
    /// The role its alert goes to.
    pub role: String,
    pub(crate) since: Timestamp,
    /// The tickets waiting on it.
    pub tickets: Vec<TicketId>,
    /// Whether its alert is written.
    pub(crate) alerted: bool,
    /// What the alert names: a red main's failed checks, the runs a CI wait
    /// is stuck on.
    pub detail: Option<String>,
}

/// The migration that holds `condition_spans`: no wait time before it ran
/// counts (a folded store keeps the table's start as `condition_spans_cut`).
pub(super) const SPANS_MIGRATION: &str = super::baseline::BASELINE;

/// One condition's line of `waits[]` (parks.md section 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitStat {
    pub(crate) condition: String,
    /// Times it opened in the window.
    pub(crate) opened: u32,
    /// Seconds it was open in the window, an open one counted to now.
    pub(crate) open_secs: i64,
    /// The most tickets it held at once, over its spans in the window.
    pub(crate) peak_tickets: u32,
}

/// Which of Amendment 15's five alerts condition `name` raises, if one.
fn alert_kind(name: &str) -> Option<AlertKind> {
    match name.split_once(':') {
        Some(("github", _)) => Some(AlertKind::GithubRepo),
        Some(("ci-queued", _)) => Some(AlertKind::CiQueued),
        _ => None,
    }
}

/// Whether `name` is a host's own wait, `host:<name>`: it holds tickets
/// and raises no alert, since worker.md's host alert covers the same fact
/// (D-341-1).
fn host_wait(name: &str) -> bool {
    name.strip_prefix("host:")
        .is_some_and(|host| !host.contains(':'))
}

/// The condition a ticket marked `host:<host>` waits on when its step has no
/// harness entry that host can run (D-164-1).
#[cfg(test)]
pub(crate) fn harness_condition(host: &str) -> String {
    format!("host:{host}:harness")
}

/// The host of a `host:<name>:harness` condition, or `None` for any other.
pub(crate) fn harness_host(name: &str) -> Option<&str> {
    name.strip_prefix("host:")?.strip_suffix(":harness")
}

/// Minutes from `since` to `now`, never below zero.
fn minutes(since: i64, now: i64) -> i64 {
    (now - since).max(0) / 60_000
}

/// Whether quota reason `why` says `provider` is out: as
/// [`crate::store::quota`] writes it, `<provider> depleted`, with or without
/// ` until <reset>`, whatever the reset.
fn names_out(why: &str, provider: &str) -> bool {
    why.strip_prefix(provider)
        .and_then(|rest| rest.strip_prefix(" depleted"))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" until "))
}

/// The figure a `yardd:<what>` condition watches, as a sentence writes it.
fn yardd_figure(what: &str) -> &str {
    match what {
        "cpu" => "CPU",
        _ => what,
    }
}

/// The alert for condition `name`, open `minutes` with `tickets` waiting,
/// in the one template (console-api.md, "One template for every post
/// `yardd` writes"): `Wait <name>: <what is wrong>`, then the sentence that
/// says it whole, then `detail`. What passes the template's three lines is
/// kept in the post's detail.
fn alert_body(name: &str, minutes: i64, tickets: usize, detail: Option<&str>) -> String {
    let (kind, what) = name.split_once(':').unwrap_or((name, ""));
    // The run and its failed jobs are what is read, so no `Wait` line comes
    // before them.
    if let Some((repo, workflow, _)) = super::workflow_alerts::parts(name) {
        let headline = super::fit_template(&format!("{workflow} failed on {repo}"));
        return super::headed(&headline, detail.unwrap_or_default());
    }
    let short = match kind {
        "github" => "GitHub does not answer".to_string(),
        "host" => match what.rsplit_once(':') {
            Some((_, "placement")) => "recurring machine faults hold new tickets".to_string(),
            Some((_, "harness")) => "no harness entry for the step".to_string(),
            Some((_, limit)) => format!("past its {limit} floor"),
            None => "its worker is not connected".to_string(),
        },
        "main" => "main is red".to_string(),
        "release" => "the nightly release is red".to_string(),
        "ci" => "checks wait past the limit".to_string(),
        "quota" => "no model entry has quota".to_string(),
        "fit" => "no host can run the pipeline".to_string(),
        "stall" => "no event for 45 minutes".to_string(),
        "churn" => "goes round without moving on".to_string(),
        "build-blockage" => "build slots held for two hours".to_string(),
        "idle" => "lanes free while tickets wait".to_string(),
        "merge-stall" => "no merge for 30 minutes".to_string(),
        "session-log" => format!("{what} has missing session logs"),
        "yardd" => format!("yardd is over its {} limit", yardd_figure(what)),
        _ => format!("open {minutes} minutes"),
    };
    let head = match kind {
        "github" if what.is_empty() => {
            format!("GitHub has not answered for {minutes} minutes; {tickets} tickets wait on it.")
        }
        "github" => format!(
            "GitHub has not answered calls for {what} for {minutes} minutes; \
             {tickets} tickets wait."
        ),
        "host" => match what.rsplit_once(':') {
            Some((host, "placement")) => format!(
                "Recurring machine faults on {host} hold new unmarked placement for {minutes} minutes; \
                 marked and already-placed tickets can still run, and placement falls back to held hosts \
                 when every eligible host with a free lane is held.",
                host = crate::values::host_names::shown_host(host)
            ),
            Some((host, "harness")) => format!(
                "{host} can run no harness entry of the step a ticket marked for it is at, \
                 for {minutes} minutes; {tickets} tickets wait on it. Steps with no entry:",
                host = crate::values::host_names::shown_host(host)
            ),
            Some((host, limit)) => format!(
                "{host} has been past its {limit} floor for {minutes} minutes, \
                 taking no ticket and starting no build; {tickets} tickets wait on it.",
                host = crate::values::host_names::shown_host(host)
            ),
            None => format!(
                "The worker for {what} has not been connected for {minutes} minutes; \
                 {tickets} tickets wait on it.",
                what = crate::values::host_names::shown_host(what)
            ),
        },
        "merge-stall" => {
            format!("{what} has a ticket ready to merge and has merged nothing for 30 minutes.")
        }
        "main" => format!(
            "Main of {what} has been red for {minutes} minutes; {tickets} tickets wait on it."
        ),
        "release" => format!("{}.", release_headline(what)),
        "ci" => format!("{tickets} tickets of {what} wait past the limit on one head's checks."),
        "quota" => format!(
            "No entry of the {what} model list has quota to run, for {minutes} minutes; \
             {tickets} tickets wait."
        ),
        "fit" => format!(
            "No host can run every step of the pipeline of {tickets} tickets, the first \
             blocked being {what}: each host refuses the harness of, or the ticket's marks \
             pass over, every entry of the step it is named for below; the tickets stay \
             ready. The cure is an entry on a harness a host runs, added to the list, or \
             that harness on a host."
        ),
        "stall" => format!(
            "{what} has had no event for 45 minutes or more while claimed or with a PR open: \
             its job may have died on a host."
        ),
        "session-log" => format!("Ended sessions of {what} have not reached the session log:"),
        "churn" => format!("{what} goes round without moving on:"),
        "yardd" => format!(
            "yardd's own {} use has been over its limit for 6 samples in a row, 5 minutes \
             apart. `yard status --history` prints them.",
            yardd_figure(what)
        ),
        "build-blockage" => format!(
            "{what} has had all build slots held by the same commands for two hours or more:"
        ),
        "idle" => format!(
            "{what} has lanes free while tickets placeable on it have waited 10 minutes or more:"
        ),
        _ => String::new(),
    };
    let detail = detail.filter(|detail| !detail.is_empty());
    let body = match (head.is_empty(), detail) {
        (true, Some(detail)) => detail.to_string(),
        (true, None) => format!("{name} has been open {minutes} minutes."),
        (false, Some(detail)) => format!("{head}\n\n{detail}"),
        (false, None) => head,
    };
    format!(
        "{}\n\n{body}",
        super::fit_template(&format!("Wait {name}: {short}"))
    )
}

/// The headline of the alert that `repo`'s release run is red (order.md,
/// Amendment 2026-12-09).
pub(crate) fn release_headline(repo: &str) -> String {
    format!("The nightly release is red on {repo}, so merges are held")
}

/// The line that closes the alert that `repo`'s release run was red.
pub(crate) fn release_cleared(repo: &str) -> String {
    format!("A release run passed on {repo}. Merges go on.")
}

/// The condition a red release run of `repo` holds merges under.
pub(crate) fn release_condition(repo: &str) -> String {
    format!("release:{repo}")
}

/// The note that condition `name`, open `minutes`, cleared.
fn clearing_note(name: &str, minutes: i64) -> String {
    let (kind, what) = name.split_once(':').unwrap_or((name, ""));
    if kind == "release" {
        return release_cleared(what);
    }
    if let Some((repo, workflow, _)) = super::workflow_alerts::parts(name) {
        return format!("A later run of {workflow} passed on {repo}.");
    }
    let what = match kind {
        "github" if what.is_empty() => "The GitHub outage".to_string(),
        "github" => format!("The GitHub outage on {what}"),
        "host" => match what.rsplit_once(':') {
            Some((host, "placement")) => {
                format!(
                    "The machine-fault hold on new unmarked placement on {}",
                    crate::values::host_names::shown_host(host)
                )
            }
            Some((host, "harness")) => {
                format!(
                    "Every ticket marked for {host} has a harness entry it can run: the wait",
                    host = crate::values::host_names::shown_host(host)
                )
            }
            Some((host, limit)) => format!(
                "{host} is back within its {limit} floor: the wait",
                host = crate::values::host_names::shown_host(host)
            ),
            None => format!(
                "The worker for {what} is connected again: its absence",
                what = crate::values::host_names::shown_host(what)
            ),
        },
        "main" => format!("Main of {what} is green again: the red main"),
        "ci" => format!("The CI wait on {what}"),
        "ci-queued" => format!("The queued CI job on {what}"),
        "quota" => format!("The quota wait on the {what} list"),
        "fit" => format!("A host fits the {what} step again: the wait"),
        "stall" => format!("{what} has an event again, or is stopped or closed: the stall"),
        "session-log" => format!("{what} has no overdue missing session logs: the gap"),
        "churn" => format!("{what} moved on: the churn"),
        "merge-stall" => format!("{what} merged, or has nothing ready to merge: the merge stall"),
        "yardd" => format!(
            "yardd's {} use is within its limit again: the breach",
            yardd_figure(what)
        ),
        "idle" => format!("{what} has no free lane a waiting ticket could take: the idle capacity"),
        _ => name.to_string(),
    };
    format!("Wait {name}: {what} cleared after {minutes} minutes.")
}

/// The name a stored row is read by: a row with no role is from before
/// D-148-1, and its `ci:<repo>` was the GitHub outage. A head-checks wait
/// is stored under `checks:<repo>` while such a row is open.
fn read_name(key: &str, role: Option<&str>) -> String {
    match (role, key.strip_prefix("ci:"), key.strip_prefix("checks:")) {
        (None, Some(repo), _) => format!("github:{repo}"),
        (_, _, Some(repo)) => format!("ci:{repo}"),
        _ => key.to_string(),
    }
}

impl Store {
    /// The key condition `name` is stored under. `github:<repo>` is the old
    /// row's `ci:<repo>` while one is open. A head-checks `ci:<repo>` is its
    /// own row, under `checks:<repo>` when that key is held by the old
    /// outage row, so the two coexist and neither rewrites the other.
    fn condition_key(&self, name: &str) -> Result<String, StoreError> {
        let legacy = |key: &str| -> Result<bool, StoreError> {
            Ok(self
                .conn
                .query_row(
                    "SELECT 1 FROM conditions WHERE key = ?1 AND role IS NULL",
                    [key],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        };
        if let Some(repo) = name.strip_prefix("github:") {
            let old = format!("ci:{repo}");
            if legacy(&old)? {
                return Ok(old);
            }
        }
        if let Some(repo) = name.strip_prefix("ci:") {
            let own = format!("checks:{repo}");
            let open = self
                .conn
                .query_row(
                    "SELECT 1 FROM conditions WHERE key = ?1",
                    [&own],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if open || legacy(name)? {
                return Ok(own);
            }
        }
        Ok(name.to_string())
    }

    /// Record that `ticket` waits on condition `name`, opening it if it is
    /// not open. Returns when it opened.
    pub(crate) fn condition_hold(
        &self,
        name: &str,
        ticket: TicketId,
    ) -> Result<Timestamp, StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        let opened = self.open_condition(&key, name)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO condition_holders (key, ticket) VALUES (?1, ?2)",
            params![key, ticket.0],
        )?;
        self.raise_peak(&key, name)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(opened)
    }

    /// Record that `ticket` waits on harness condition `name` at the step
    /// whose job is `kind`: held as [`Self::condition_hold`] holds, and the
    /// detail its alert names is one `<ticket> at <kind>` per holder.
    #[cfg(test)]
    pub(crate) fn harness_hold(
        &self,
        name: &str,
        ticket: TicketId,
        kind: &str,
        tier: Tier,
        skipped: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.join()?;
        self.condition_hold(name, ticket)?;
        self.conn.execute(
            "UPDATE condition_holders SET kind = ?3, tier = ?4, skipped = ?5 \
             WHERE key = ?1 AND ticket = ?2",
            params![
                self.condition_key(name)?,
                ticket.0,
                kind,
                tier.to_string(),
                serde_json::to_string(skipped)?
            ],
        )?;
        self.harness_detail(name, Some((ticket, kind)))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Each holder of harness condition `name` with the kind of job and the
    /// tier it waits at, oldest ticket first. A holder with none recorded is
    /// left out.
    pub(crate) fn harness_holders(
        &self,
        name: &str,
    ) -> Result<Vec<(TicketId, JobKind, Tier)>, StoreError> {
        let key = self.condition_key(name)?;
        let rows: Vec<(i64, Option<String>, Option<String>)> = self
            .conn
            .prepare(
                "SELECT ticket, kind, tier FROM condition_holders WHERE key = ?1 ORDER BY ticket",
            )?
            .query_map([&key], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        fn word<T: serde::de::DeserializeOwned>(text: String) -> serde_json::Result<T> {
            serde_json::from_value(serde_json::Value::String(text))
        }
        let mut holders = Vec::new();
        for (ticket, kind, tier) in rows {
            if let (Some(kind), Some(tier)) = (kind, tier) {
                holders.push((TicketId(ticket), word(kind)?, word(tier)?));
            }
        }
        Ok(holders)
    }

    /// Each holder of harness condition `name` whose ticket has lost a
    /// `not-harness` mark since the wait began: the mark it was held under is
    /// gone, so the gap may be too. Read from yardd's own state, so it holds
    /// while the host's worker is not connected.
    pub(crate) fn harness_unmarked(&self, name: &str) -> Result<Vec<TicketId>, StoreError> {
        let key = self.condition_key(name)?;
        let rows: Vec<(i64, Option<String>)> = self
            .conn
            .prepare("SELECT ticket, skipped FROM condition_holders WHERE key = ?1")?
            .query_map([&key], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut lost = Vec::new();
        for (id, skipped) in rows {
            let skipped: Vec<String> = match skipped {
                Some(text) => serde_json::from_str(&text)?,
                None => continue,
            };
            let now = self.ticket(TicketId(id))?.not_harness;
            if skipped.iter().any(|name| !now.contains(name)) {
                lost.push(TicketId(id));
            }
        }
        Ok(lost)
    }

    /// Rewrite harness condition `name`'s detail: the line of each ticket
    /// that still holds it, with `add`'s line in place of that ticket's own.
    fn harness_detail(&self, name: &str, add: Option<(TicketId, &str)>) -> Result<(), StoreError> {
        let key = self.condition_key(name)?;
        let Some(stored) = self
            .conn
            .query_row(
                "SELECT detail FROM conditions WHERE key = ?1",
                [&key],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
        else {
            return Ok(());
        };
        let holders: Vec<TicketId> = self
            .conn
            .prepare("SELECT ticket FROM condition_holders WHERE key = ?1 ORDER BY ticket")?
            .query_map([&key], |row| row.get(0).map(TicketId))?
            .collect::<Result<_, _>>()?;
        let mut lines: std::collections::BTreeMap<TicketId, String> = stored
            .iter()
            .flat_map(|detail| detail.split("; "))
            .filter_map(|line| {
                let (id, _) = line.split_once(' ')?;
                Some((id.parse().ok()?, line.to_string()))
            })
            .filter(|(id, _)| holders.contains(id))
            .collect();
        if let Some((ticket, kind)) = add {
            lines.insert(ticket, format!("{ticket} at {kind}"));
        }
        let detail = lines.into_values().collect::<Vec<_>>().join("; ");
        self.conn.execute(
            "UPDATE conditions SET detail = ?2 WHERE key = ?1",
            params![key, (!detail.is_empty()).then_some(detail)],
        )?;
        Ok(())
    }

    /// Open the row `key` for condition `name` when it is not open, with a
    /// new row of `condition_spans`; return when it opened.
    fn open_condition(&self, key: &str, name: &str) -> Result<Timestamp, StoreError> {
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO conditions (key, opened_at, role) VALUES (?1, ?2, ?3)",
            params![key, self.now().0, self.condition_role(name)],
        )?;
        if inserted == 1 {
            self.conn.execute(
                "INSERT INTO condition_spans (condition, opened_at) VALUES (?1, ?2)",
                params![name, self.now().0],
            )?;
        }
        let opened = self.conn.query_row(
            "SELECT opened_at FROM conditions WHERE key = ?1",
            [key],
            |row| row.get(0),
        )?;
        Ok(Timestamp(opened))
    }

    /// Condition `name` is open with exactly `tickets` waiting and `detail`
    /// as what its alert names: opened when it was not, its holders
    /// replaced. For a condition `yardd` reads whole each tick: a host's
    /// worker, a repo's main.
    pub(crate) fn condition_set(
        &self,
        name: &str,
        tickets: &[TicketId],
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        self.open_condition(&key, name)?;
        self.conn
            .execute("DELETE FROM condition_holders WHERE key = ?1", [&key])?;
        for ticket in tickets {
            self.conn.execute(
                "INSERT OR IGNORE INTO condition_holders (key, ticket) VALUES (?1, ?2)",
                params![key, ticket.0],
            )?;
        }
        self.raise_peak(&key, name)?;
        self.conn.execute(
            "UPDATE conditions SET detail = ?2 WHERE key = ?1",
            params![key, detail],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Open condition `name` when it is not, keeping its holders, with
    /// `detail` as what its alert names. For a condition `yardd` opens on
    /// what it reads and that holds whether or not a ticket waits on it: a
    /// red release run (order.md, Amendment 2026-12-09).
    pub(crate) fn condition_open(
        &self,
        name: &str,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        self.open_condition(&key, name)?;
        self.conn.execute(
            "UPDATE conditions SET detail = ?2 WHERE key = ?1",
            params![key, detail],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// The repos whose release run `yardd` last read red: each with an open
    /// `release:<repo>` condition.
    pub(crate) fn release_held(&self) -> Result<std::collections::BTreeSet<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT substr(key, 9) FROM conditions WHERE key LIKE 'release:%'")?;
        let repos = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(repos)
    }

    /// Keep quota condition `name` (`docs/design/models.md`, section 4) for
    /// a reader that sees only some of its holders, in one transaction that
    /// reads the holders it keeps: those now holding it for which `keeps` is
    /// true, and the tickets of `add`, each with the reasons it waits, which
    /// replace any it had. What the condition names is then every holder's
    /// reasons ([`Self::quota_detail`]). A pass that holds the condition
    /// while this runs is read in the transaction or writes after it, so its
    /// hold is never replaced with a stale snapshot; no holder left closes
    /// it. Nothing is opened for no holder.
    pub(crate) fn quota_keep(
        &self,
        name: &str,
        add: &[(TicketId, Vec<String>)],
        keeps: impl Fn(TicketId) -> bool,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let key = self.condition_key(name)?;
            let mut holders: std::collections::BTreeMap<TicketId, Vec<String>> = self
                .quota_reasons(&key)?
                .into_iter()
                .filter(|(id, _)| keeps(*id))
                .collect();
            holders.extend(add.iter().cloned());
            if holders.is_empty() {
                self.condition_close(name)?;
                return Ok(());
            }
            let tickets: Vec<TicketId> = holders.keys().copied().collect();
            self.condition_set(name, &tickets, None)?;
            let key = self.condition_key(name)?;
            for (id, reasons) in &holders {
                self.conn.execute(
                    "UPDATE condition_holders SET reasons = ?3 WHERE key = ?1 AND ticket = ?2",
                    params![key, id.0, serde_json::to_string(reasons)?],
                )?;
            }
            self.quota_detail(name)
        })
    }

    /// Each holder of the condition under `key` with the reasons it waits,
    /// as the holder last gave them.
    fn quota_reasons(
        &self,
        key: &str,
    ) -> Result<std::collections::BTreeMap<TicketId, Vec<String>>, StoreError> {
        let rows: Vec<(i64, Option<String>)> = self
            .conn
            .prepare("SELECT ticket, reasons FROM condition_holders WHERE key = ?1")?
            .query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut holders = std::collections::BTreeMap::new();
        for (ticket, reasons) in rows {
            let reasons = match reasons {
                Some(text) => serde_json::from_str(&text)?,
                None => Vec::new(),
            };
            holders.insert(TicketId(ticket), reasons);
        }
        Ok(holders)
    }

    /// Rewrite quota condition `name`'s detail: the union of the reasons of
    /// the tickets that hold it now, each once, with the tickets waiting on
    /// it (t-352). A reason that names a provider stays while the provider
    /// is out, matched by provider and written with the reset it has now,
    /// not the one the holder read; one a family rule gives stays while its
    /// holder does. `None` for no reason.
    fn quota_detail(&self, name: &str) -> Result<(), StoreError> {
        let key = self.condition_key(name)?;
        let view = self.quota_view(&self.quota)?;
        let out: Vec<(&String, &String)> = view.held.iter().chain(&view.out).collect();
        let mut named: Vec<(String, Vec<TicketId>)> = Vec::new();
        for (id, reasons) in self.quota_reasons(&key)? {
            for why in reasons {
                let why = match why.ends_with(" wrote the change") {
                    true => why,
                    false => match out.iter().find(|(provider, _)| names_out(&why, provider)) {
                        Some((_, now)) => (*now).clone(),
                        // A floor or `critical` reason stays while the
                        // reading still gives it, word for word.
                        None if view
                            .out
                            .values()
                            .chain(view.critical.values())
                            .any(|now| *now == why) =>
                        {
                            why
                        }
                        None => continue,
                    },
                };
                match named.iter_mut().find(|(named, _)| *named == why) {
                    Some((_, waiting)) if waiting.contains(&id) => {}
                    Some((_, waiting)) => waiting.push(id),
                    None => named.push((why, vec![id])),
                }
            }
        }
        let detail = (!named.is_empty()).then(|| {
            let named: Vec<String> = named
                .iter()
                .map(|(why, waiting)| {
                    let waiting: Vec<String> = waiting.iter().map(ToString::to_string).collect();
                    format!("{why} ({})", waiting.join(", "))
                })
                .collect();
            format!("Out: {}.", named.join("; "))
        });
        self.conn.execute(
            "UPDATE conditions SET detail = ?2 WHERE key = ?1",
            params![key, detail],
        )?;
        Ok(())
    }

    /// Write condition `name`'s alert, once, when it has been open
    /// `after_minutes`: the check and the write are one transaction, so two
    /// passes cannot both write it. `detail`, when given, is stored as what
    /// the alert names. Returns whether it wrote.
    pub(crate) fn condition_alert(
        &self,
        name: &str,
        after_minutes: u32,
        detail: Option<&str>,
    ) -> Result<bool, StoreError> {
        self.condition_alert_since(name, after_minutes, detail, None)
    }

    /// [`Self::condition_alert`], with `since` the time the wait began
    /// when it began before the condition opened: a queued check's own
    /// clock. The owner's card gives how long since then.
    pub(crate) fn condition_alert_since(
        &self,
        name: &str,
        after_minutes: u32,
        detail: Option<&str>,
        since: Option<Timestamp>,
    ) -> Result<bool, StoreError> {
        if host_wait(name) {
            return Ok(false);
        }
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        let row: Option<(i64, Option<i64>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT opened_at, alert, detail FROM conditions WHERE key = ?1",
                [&key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((opened, None, stored)) = row else {
            return Ok(false);
        };
        let open = minutes(opened, self.now().0);
        if open < i64::from(after_minutes) {
            return Ok(false);
        }
        // A quota alert names the readings as they stand when it is posted,
        // not as the last `quota_keep` read them: a reset moved since is
        // written in this transaction (t-352).
        let stored = match name.starts_with("quota:") {
            true => {
                self.quota_detail(name)?;
                self.conn.query_row(
                    "SELECT detail FROM conditions WHERE key = ?1",
                    [&key],
                    |row| row.get(0),
                )?
            }
            false => stored,
        };
        let detail = detail.map(str::to_string).or(stored);
        // A red main's alert names its failed checks: with none read yet, it
        // waits for the read, which the dispatcher retries every tick.
        if detail.is_none() && (name.starts_with("main:") || name.starts_with("release:")) {
            return Ok(false);
        }
        let tickets: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM condition_holders WHERE key = ?1",
            [&key],
            |row| row.get(0),
        )?;
        let began = since.map_or(opened, |since| since.0.min(opened));
        let card = self.five_card(name, &key, began, tickets as usize, detail.as_deref())?;
        let post = match (alert_kind(name), card) {
            (Some(kind), Some(card)) => {
                let raised = self.raise_alert(Raise {
                    kind,
                    key: name.to_string(),
                    card,
                    ticket: None,
                    subject: None,
                    away: None,
                })?;
                match raised {
                    Some(post) => post.id,
                    // An alert for this cause is open from before.
                    None => return Ok(false),
                }
            }
            _ => {
                let body = alert_body(name, open, tickets as usize, detail.as_deref());
                self.condition_post(name, PostKind::Alert, None, &body)?
            }
        };
        self.conn.execute(
            "UPDATE conditions SET alert = ?2, detail = ?3 WHERE key = ?1",
            params![key, post, detail],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(true)
    }

    /// Alert every open condition with none yet that has been open its
    /// time: `after_minutes`, and none for `ci:` and `ci-queued:`, which a
    /// ticket holds only once past its own limit. The dispatcher's sweep, so
    /// a condition no pass comes back to (a host that is down) still
    /// alerts. Returns how many it wrote.
    #[cfg(test)]
    pub(crate) fn alert_due_conditions(&self, after_minutes: u32) -> Result<usize, StoreError> {
        self.alert_due_conditions_except(after_minutes, &|_| false)
    }

    /// [`Self::alert_due_conditions`], leaving out each condition `skip`
    /// names: one whose cause cannot be read now. The first alert step of
    /// the dispatcher's pass: the owner's cards of the pass's alerts wait
    /// for [`Store::alert_owner_quiet`], so more than three go as one.
    pub(crate) fn alert_due_conditions_except(
        &self,
        after_minutes: u32,
        skip: &dyn Fn(&str) -> bool,
    ) -> Result<usize, StoreError> {
        let mut written = 0;
        for open in self.open_conditions()? {
            if open.alerted || skip(&open.name) {
                continue;
            }
            let after = match open.name.split_once(':') {
                Some(("ci" | "ci-queued" | "fit" | "stall" | "churn" | "idle", _)) => 0,
                _ => after_minutes,
            };
            if self.condition_alert(&open.name, after, None)? {
                written += 1;
            }
        }
        Ok(written)
    }

    /// `ticket` no longer waits on condition `name`. The last holder to
    /// release closes it; one closed after its alert writes the clearing
    /// note to the same role, replying to the alert. Returns whether it
    /// closed.
    pub(crate) fn condition_release(
        &self,
        name: &str,
        ticket: TicketId,
    ) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        self.conn.execute(
            "DELETE FROM condition_holders WHERE key = ?1 AND ticket = ?2",
            params![key, ticket.0],
        )?;
        let left: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM condition_holders WHERE key = ?1",
            [&key],
            |row| row.get(0),
        )?;
        // A red release run's condition is open while the run is red, held or
        // not: only the dispatcher's read closes it.
        let closed =
            left == 0 && !name.starts_with("release:") && self.close_condition(&key, name)?;
        if !closed && harness_host(name).is_some() {
            self.harness_detail(name, None)?;
        }
        // The holder's reasons go with it.
        if !closed && name.starts_with("quota:") {
            self.quota_detail(name)?;
        }
        // Other holders remain: this holder's removal still commits.
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(closed)
    }

    /// A pass over `ticket` got past condition `name`: when `ticket` held it,
    /// the wait is over for every holder, and the condition closes as
    /// [`Self::condition_close`] does. A ticket that did not hold it changes
    /// nothing. Returns whether it closed.
    pub(crate) fn condition_clear(&self, name: &str, ticket: TicketId) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        let held = self
            .conn
            .query_row(
                "SELECT 1 FROM condition_holders WHERE key = ?1 AND ticket = ?2",
                params![key, ticket.0],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let closed = held && self.close_condition(&key, name)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(closed)
    }

    /// Set what open condition `name` names: its alert's detail, and the line
    /// a brief shows. Nothing when it is not open.
    pub(crate) fn condition_detail(
        &self,
        name: &str,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        let key = self.condition_key(name)?;
        self.conn.execute(
            "UPDATE conditions SET detail = ?2 WHERE key = ?1",
            params![key, detail],
        )?;
        Ok(())
    }

    /// Close condition `name` whoever holds it, with the clearing note when
    /// it had alerted. Returns whether it was open.
    pub(crate) fn condition_close(&self, name: &str) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let key = self.condition_key(name)?;
        let closed = self.close_condition(&key, name)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(closed)
    }

    fn close_condition(&self, key: &str, name: &str) -> Result<bool, StoreError> {
        let row: Option<(i64, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT opened_at, alert FROM conditions WHERE key = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((opened, alert)) = row else {
            return Ok(false);
        };
        self.conn
            .execute("DELETE FROM condition_holders WHERE key = ?1", [key])?;
        self.conn
            .execute("DELETE FROM conditions WHERE key = ?1", [key])?;
        self.conn.execute(
            "UPDATE condition_spans SET closed_at = ?2 WHERE condition = ?1 AND closed_at IS NULL",
            params![name, self.now().0],
        )?;
        let open_ms = (self.now().0 - opened).max(0);
        if alert_kind(name).is_some() && self.end_alerts(name, &wait_cleared(name, open_ms))? > 0 {
            return Ok(true);
        }
        if let Some(alert) = alert {
            let body = match self.condition_role(name).as_str() {
                OWNER => wait_cleared(name, open_ms),
                _ => clearing_note(name, minutes(opened, self.now().0)),
            };
            self.clear_alert(name, alert, &body)?;
        }
        Ok(true)
    }

    /// Close the topic of condition `name`'s alert `alert`, and each copy's,
    /// with `body`. An alert from before alerts to a role were topics gets
    /// the clearing line as a note replying to it, as it did then.
    fn clear_alert(&self, name: &str, alert: i64, body: &str) -> Result<(), StoreError> {
        // The roles the alert went to, as it was raised: its own addressee,
        // each copy kept for it, and each copy written before copies were
        // kept, found by its text. None of it reads `[alerts]`, which may
        // name other roles by now.
        let role = self.condition_role(name);
        let root = self.post(alert)?;
        let mut roots = vec![(root.addressee.clone(), alert)];
        for copy in self.alert_copies(name)? {
            roots.push((self.post(copy)?.addressee, copy));
        }
        for (to, copy) in self.untracked_copies(&root)? {
            if !roots.iter().any(|(_, kept)| *kept == copy) {
                roots.push((to, copy));
            }
        }
        for (to, root) in roots {
            let to = match to.is_empty() {
                true => role.clone(),
                false => to,
            };
            let post = self.post(root)?;
            match self.is_root(&post)? {
                true if self.refuse_settled(root).is_ok() => {
                    let note = (!name.starts_with("build-blockage:")).then_some(body);
                    self.resolve_topic(root, super::commitments::YARDD, note)?;
                }
                true => {}
                false => {
                    self.new_post(&NewPost {
                        sender: "yardd".to_string(),
                        addressee: Some(to),
                        kind: PostKind::Post,
                        ticket: None,
                        reply_to: Some(root),
                        body: body.to_string(),
                    })?;
                }
            }
        }
        self.conn
            .execute("DELETE FROM alert_copies WHERE key = ?1", [name])?;
        Ok(())
    }

    /// The role condition `name`'s alert goes to: the first `[alerts]`
    /// names for it, the owner when no key routes it.
    pub(crate) fn condition_role(&self, name: &str) -> String {
        self.condition_roles_now(name).0
    }

    /// Whether a condition routes only to this role, without additional copies.
    pub(crate) fn condition_only_role(&self, name: &str, role: &str) -> bool {
        let (first, rest) = self.condition_roles_now(name);
        first == role && rest.is_empty()
    }

    /// [`Self::condition_role`] and the other roles sent the same.
    fn condition_roles_now(&self, name: &str) -> (String, Vec<String>) {
        if name.starts_with("build-blockage:") {
            if let Some(chief) = &self.chief {
                return (chief.clone(), Vec::new());
            }
            let list = &self.routing.alerts.idle;
            return (list.first().to_string(), Vec::new());
        }
        let alerts = &self.routing.alerts;
        match alerts.condition(name, |of| self.role_of(of)) {
            Some(list) => (list.first().to_string(), list.rest().to_vec()),
            None => (OWNER.to_string(), Vec::new()),
        }
    }

    /// The role of the repo a condition is about. A ticket the store does
    /// not hold has no repo, so its alert goes to the triage role.
    fn role_of(&self, of: RepoOf<'_>) -> String {
        match of {
            RepoOf::Repo(repo) => self.repo_role(repo),
            RepoOf::Ticket(id) => {
                let repo = id
                    .parse()
                    .ok()
                    .and_then(|id| self.ticket_repo(id).ok().flatten());
                self.repo_role(repo.as_deref().unwrap_or_default())
            }
        }
    }

    /// Raise the open span of condition `name` to the tickets holding the
    /// row `key` now, when that is more than its peak so far.
    fn raise_peak(&self, key: &str, name: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE condition_spans SET peak_tickets = MAX(peak_tickets,
                 (SELECT COUNT(*) FROM condition_holders WHERE key = ?1))
             WHERE condition = ?2 AND closed_at IS NULL",
            params![key, name],
        )?;
        Ok(())
    }

    /// `waits[]` of `GET /api/rounds` (parks.md section 5, D-158-1) over the
    /// window from `since` to now, and where the record starts for it: the
    /// later of `since` and the time `condition_spans` was added, before
    /// which nothing was recorded. Per condition: the spans that opened in
    /// the window, counted whole (D-158-4): the seconds each was open, to its
    /// close or now, and the most tickets one of them held at once. A span
    /// that opened before the window is not counted and nothing is clipped.
    /// Longest open first.
    pub(crate) fn wait_report(
        &self,
        since: Timestamp,
    ) -> Result<(Vec<WaitStat>, Timestamp), StoreError> {
        let added: i64 = self.conn.query_row(
            "SELECT applied_at FROM migrations WHERE name = ?1",
            [SPANS_MIGRATION],
            |row| row.get(0),
        )?;
        let cut: i64 = self
            .conn
            .query_row("SELECT cut_at FROM condition_spans_cut", [], |row| {
                row.get(0)
            })
            .unwrap_or(0);
        let from = since.0.max(added).max(cut);
        let now = self.now().0;
        let mut statement = self.conn.prepare(
            "SELECT condition, opened_at, closed_at, peak_tickets FROM condition_spans
             WHERE opened_at >= ?1 ORDER BY id",
        )?;
        let rows: Vec<(String, i64, Option<i64>, u32)> = statement
            .query_map([from], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut waits: Vec<(WaitStat, i64)> = Vec::new();
        for (condition, opened, closed, peak) in rows {
            let open_ms = (closed.unwrap_or(now).min(now) - opened).max(0);
            let index = match waits.iter().position(|(w, _)| w.condition == condition) {
                Some(index) => index,
                None => {
                    waits.push((
                        WaitStat {
                            condition,
                            opened: 0,
                            open_secs: 0,
                            peak_tickets: 0,
                        },
                        0,
                    ));
                    waits.len() - 1
                }
            };
            let (wait, ms) = &mut waits[index];
            wait.opened += 1;
            wait.peak_tickets = wait.peak_tickets.max(peak);
            *ms += open_ms;
        }
        let mut waits: Vec<WaitStat> = waits
            .into_iter()
            .map(|(mut wait, ms)| {
                wait.open_secs = ms / 1000;
                wait
            })
            .collect();
        waits.sort_by(|a, b| {
            b.open_secs
                .cmp(&a.open_secs)
                .then(b.opened.cmp(&a.opened))
                .then(a.condition.cmp(&b.condition))
        });
        Ok((waits, Timestamp(from)))
    }

    /// The daily delete of `condition_spans` (D-158-1): closed rows that
    /// closed before `before` go, and the cut moves forward to `before`,
    /// never back. Returns the rows deleted.
    pub(crate) fn prune_condition_spans(&self, before: Timestamp) -> Result<usize, StoreError> {
        let tx = self.transaction()?;
        let deleted = self.conn.execute(
            "DELETE FROM condition_spans WHERE closed_at IS NOT NULL AND closed_at < ?1",
            [before.0],
        )?;
        self.conn.execute(
            "INSERT INTO condition_spans_cut (id, cut_at) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET cut_at = MAX(cut_at, excluded.cut_at)",
            [before.0],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// The names of the conditions `ticket` holds, oldest first. Reads only
    /// that ticket's: no other condition or holder.
    pub(crate) fn conditions_held(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT c.key, c.role FROM condition_holders h JOIN conditions c ON c.key = h.key
             WHERE h.ticket = ?1 ORDER BY c.opened_at, c.key",
        )?;
        let names = statement
            .query_map([ticket.0], |row| {
                let key: String = row.get(0)?;
                let role: Option<String> = row.get(1)?;
                Ok(read_name(&key, role.as_deref()))
            })?
            .collect::<Result<_, _>>()?;
        Ok(names)
    }

    /// Every open condition, oldest first.
    pub fn open_conditions(&self) -> Result<Vec<OpenCondition>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key, role, opened_at, alert IS NOT NULL, detail FROM conditions
             ORDER BY opened_at, key",
        )?;
        type Row = (String, Option<String>, i64, bool, Option<String>);
        let rows: Vec<Row> = statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut holders = self
            .conn
            .prepare("SELECT ticket FROM condition_holders WHERE key = ?1 ORDER BY ticket")?;
        let mut open = Vec::with_capacity(rows.len());
        for (key, role, since, alerted, detail) in rows {
            let tickets = holders
                .query_map([&key], |row| row.get(0).map(TicketId))?
                .collect::<Result<_, _>>()?;
            let name = read_name(&key, role.as_deref());
            open.push(OpenCondition {
                role: role.unwrap_or_else(|| self.condition_role(&name)),
                name,
                since: Timestamp(since),
                tickets,
                alerted,
                detail,
            });
        }
        Ok(open)
    }

    /// Write `yardd`'s `kind` post for condition `name` to its role and to
    /// each other role `[alerts]` names for it, one post each: an alert
    /// is no topic, so it takes no copies. A clearing note replies to the
    /// alert its role was sent. Returns the role's post id.
    fn condition_post(
        &self,
        name: &str,
        kind: PostKind,
        alert: Option<i64>,
        body: &str,
    ) -> Result<i64, StoreError> {
        let (role, also) = self.condition_roles_now(name);
        let role = role.as_str();
        let mut first = 0;
        for to in std::iter::once(role).chain(also.iter().map(String::as_str)) {
            let reply_to = match alert {
                Some(alert) if to != role => self.alert_copy(alert, to)?,
                alert => alert,
            };
            // A red release run's alert carries its own headline.
            let body = match (kind, name.strip_prefix("release:")) {
                (PostKind::Alert, Some(repo)) => super::headed(&release_headline(repo), body),
                _ => body.to_string(),
            };
            let post = self.new_post_with(
                &NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some(to.to_string()),
                    kind,
                    ticket: None,
                    reply_to,
                    body,
                },
                &[],
                (None, None),
                None,
            )?;
            // A red run's alert waits for no sweep (roles.md, "Alert
            // sweeps"), and a red main's for no shared one.
            if kind == PostKind::Alert
                && (name.starts_with("release:")
                    || name.starts_with("workflow:")
                    || (self.routing.sweep.minutes > 0 && name.starts_with("main:")))
            {
                self.immediate_alert(&post)?;
            }
            match to == role {
                true => first = post.id,
                // Kept, so the clearing finds it whatever `[alerts]` says
                // by then.
                false if kind == PostKind::Alert => self.keep_alert_copy(name, post.id)?,
                false => {}
            }
        }
        Ok(first)
    }

    /// The owner's card for condition `name`, stored under `key` and open
    /// since `opened`, when it is one of Amendment 15's five alerts
    /// (console-api.md Amendment 14).
    fn five_card(
        &self,
        name: &str,
        key: &str,
        opened: i64,
        waiting: usize,
        detail: Option<&str>,
    ) -> Result<Option<Card>, StoreError> {
        if alert_kind(name).is_none() {
            return Ok(None);
        }
        let open_ms = (self.now().0 - opened).max(0);
        let (kind, what) = name.split_once(':').unwrap_or((name, ""));
        let card = match kind {
            "github" => github_card(what, open_ms, waiting, detail),
            "ci-queued" => {
                let first: Option<i64> = self
                    .conn
                    .query_row(
                        "SELECT ticket FROM condition_holders WHERE key = ?1 ORDER BY ticket",
                        [key],
                        |row| row.get(0),
                    )
                    .optional()?;
                match first.map(|id| self.ticket(TicketId(id))).transpose()? {
                    Some(ticket) => queued_card(ticket.id, open_ms, waiting, detail),
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(card))
    }

    /// The copy of alert `alert` that `to` was sent with it.
    fn alert_copy(&self, alert: i64, to: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT c.id FROM posts c, posts a
                 WHERE a.id = ?1 AND c.id > a.id AND c.sender = 'yardd'
                   AND c.addressee = ?2 AND c.kind = 'alert' AND c.body = a.body
                 ORDER BY c.id LIMIT 1",
                params![alert, to],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The copies of alert `root` to roles other than its own, whoever they
    /// went to: yardd's alerts after it with its text. A copy written
    /// before copies were kept in `alert_copies` is found only so.
    fn untracked_copies(
        &self,
        root: &crate::store::Post,
    ) -> Result<Vec<(String, i64)>, StoreError> {
        Ok(self
            .conn
            .prepare(
                "SELECT addressee, id FROM posts
                 WHERE id > ?1 AND sender = 'yardd' AND kind = 'alert' AND body = ?2
                   AND addressee IS NOT NULL AND addressee IS NOT ?3
                 ORDER BY id",
            )?
            .query_map(params![root.id, root.body, root.addressee], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::posts::Post;
    use crate::store::testing::{store, ticket};

    /// The posts sent to `addressee`, and each later post in a thread one of
    /// them started: a close is addressed to `all`, its thread's subscribers.
    /// A post's text and its detail: what passes the template's three
    /// lines is kept in the detail.
    fn whole(post: &Post) -> String {
        format!(
            "{}\n{}",
            post.body,
            post.detail.as_deref().unwrap_or_default()
        )
    }

    fn posts_to(store: &Store, addressee: &str) -> Vec<Post> {
        let posts = store.posts_since(crate::values::ids::Timestamp(0)).unwrap();
        let roots: Vec<i64> = posts
            .iter()
            .filter(|post| post.addressee == addressee)
            .map(|post| post.id)
            .collect();
        posts
            .into_iter()
            .filter(|post| {
                post.addressee == addressee
                    || post.topic.is_some_and(|topic| roots.contains(&topic))
            })
            .collect()
    }

    /// The routing of a team of `ops`, `pace` and `design`, with `alerts` as
    /// its `[alerts]`, and `surveyor` taking what that leaves out.
    fn routed(alerts: &str) -> crate::store::ParkRouting {
        let mut alerts: crate::values::routing::Alerts = toml::from_str(alerts).unwrap();
        alerts.fill("surveyor");
        let mut routing = crate::store::testing::routing();
        for role in ["ops", "pace", "design"] {
            routing.roles.push(role.to_string());
            routing.set_up.push(role.to_string());
        }
        crate::store::ParkRouting { alerts, ..routing }
    }

    fn open_alerts(store: &Store, roles: &[&str]) -> Vec<bool> {
        roles
            .iter()
            .map(|role| {
                let [alert] = posts_to(store, role)
                    .into_iter()
                    .filter(|post| post.kind == PostKind::Alert)
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap_or_else(|posts| panic!("{role} has one alert: {posts:?}"));
                store.topic(alert.id).unwrap().open
            })
            .collect()
    }

    #[test]
    fn placement_hold_alert_and_clear_describe_the_actual_hold() {
        let (mut store, _) = store();
        store.set_routing(routed("host = \"ops\"")).unwrap();
        let t = ticket(&store, "a", &[]).id;
        let name = "host:host-a:placement";
        store.condition_hold(name, t).unwrap();
        assert!(store.condition_alert(name, 0, Some("disk fault")).unwrap());
        let posts = posts_to(&store, "ops");
        assert_eq!(posts.len(), 1);
        let alert = whole(&posts[0]);
        assert!(
            alert.contains("Recurring machine faults on host-a hold new unmarked placement"),
            "{alert}"
        );
        assert!(
            alert.contains("marked and already-placed tickets can still run"),
            "{alert}"
        );
        assert!(
            alert.contains("when every eligible host with a free lane is held"),
            "{alert}"
        );
        assert!(alert.contains("disk fault"), "{alert}");
        assert!(!alert.contains("floor"), "{alert}");
        assert!(!alert.contains("taking no ticket"), "{alert}");
        assert!(!alert.contains("starting no build"), "{alert}");
        assert!(store.condition_release(name, t).unwrap());
        let posts = posts_to(&store, "ops");
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[1].reply_to, Some(posts[0].id));
        assert!(
            whole(&posts[1]).contains(
                "The machine-fault hold on new unmarked placement on host-a cleared after"
            ),
            "{}",
            whole(&posts[1])
        );
    }

    /// console-api.md (Alerts a role acts on): each role a key lists after
    /// the first gets a copy of the alert, and the alert's end closes every
    /// copy, whatever `[alerts]` says by then.
    #[test]
    fn a_condition_alert_closes_the_copies_it_wrote_after_the_routes_change() {
        let (mut store, _) = store();
        store
            .set_routing(routed("main = [\"ops\", \"pace\"]"))
            .unwrap();
        let t = ticket(&store, "a", &[]).id;
        store.condition_hold("main:r", t).unwrap();
        assert!(store.condition_alert("main:r", 0, Some("test")).unwrap());
        assert_eq!(open_alerts(&store, &["ops", "pace"]), [true, true]);
        // A reload drops pace from the key, and adds design.
        store
            .set_routing(routed("main = [\"ops\", \"design\"]"))
            .unwrap();
        assert!(store.condition_release("main:r", t).unwrap());
        assert_eq!(open_alerts(&store, &["ops", "pace"]), [false, false]);
        assert!(
            posts_to(&store, "design").is_empty(),
            "no copy was written to design, so nothing clears there"
        );
    }

    /// F-3469, F-3476: an alert raised before copies were kept has its
    /// flywheel copy only as a post. The alert's end closes it, whatever
    /// `[alerts] github` lists by then.
    #[test]
    fn a_github_alert_from_before_copies_were_kept_closes_its_copy_after_a_route_change() {
        for github in ["[\"ops\", \"pace\"]", "\"ops\""] {
            let (mut store, _) = store();
            let t = ticket(&store, "a", &[]).id;
            store.condition_hold("github", t).unwrap();
            assert!(store.condition_alert("github", 0, Some("down")).unwrap());
            assert_eq!(
                open_alerts(&store, &["switchyard", "flywheel"]),
                [true, true]
            );
            // The upgrade: no copy was recorded for the alert before it.
            store.conn.execute("DELETE FROM alert_copies", []).unwrap();
            store
                .set_routing(routed(&format!("github = {github}")))
                .unwrap();
            assert!(store.condition_release("github", t).unwrap());
            assert_eq!(
                open_alerts(&store, &["switchyard", "flywheel"]),
                [false, false],
                "github = {github}"
            );
        }
    }

    /// The five alerts that are not conditions' own: a key's list reaches
    /// every role, and the cause's end closes each copy.
    #[test]
    fn a_role_alert_goes_to_every_role_its_key_lists_and_ends_with_all_of_them() {
        let (mut store, _) = store();
        store
            .set_routing(routed("host = [\"ops\", \"pace\", \"ops\"]"))
            .unwrap();
        store.waiter_opened("ops", None).unwrap();
        let raise = || crate::store::alerts::Raise {
            kind: crate::store::alerts::AlertKind::Host,
            key: "host box".to_string(),
            card: crate::store::cards::Card {
                first: "Box is down".to_string(),
                means: "One ticket waits.".to_string(),
                act: Vec::new(),
                controls: Vec::new(),
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        };
        store.raise_alert(raise()).unwrap().expect("an alert");
        assert_eq!(open_alerts(&store, &["ops", "pace"]), [true, true]);
        // The copy is a fault alert too: its holder cannot close it early.
        let copy = posts_to(&store, "pace")[0].id;
        assert!(store.resolve_topic(copy, "pace", Some("done")).is_err());
        // The routes change before the cause ends.
        store.set_routing(routed("host = \"ops\"")).unwrap();
        assert_eq!(store.end_alerts("host box", "Box is back").unwrap(), 1);
        assert_eq!(open_alerts(&store, &["ops", "pace"]), [false, false]);
    }

    /// t-1598: with `stall` and `churn` unset, each ticket's alert goes to
    /// its repo's role.
    #[test]
    fn unset_stall_and_churn_go_to_the_tickets_repos_role() {
        let (mut store, _) = store();
        let mut routing = routed("");
        routing.repo_roles = [
            ("example/widgets".to_string(), "ops".to_string()),
            ("example/gadgets".to_string(), "design".to_string()),
        ]
        .into();
        store.set_routing(routing).unwrap();
        let widget = ticket(&store, "a", &[]).id;
        let mut other = crate::store::testing::new_ticket("b", &[]);
        other.repo = "example/gadgets".to_string();
        let gadget = store.new_ticket(&other).unwrap().id;
        let mut sent = Vec::new();
        for (id, role) in [(widget, "ops"), (gadget, "design")] {
            for kind in ["stall", "churn"] {
                let name = format!("{kind}:{id}");
                store.condition_hold(&name, id).unwrap();
                assert!(store.condition_alert(&name, 0, None).unwrap());
                sent.push((kind, role, store.condition_role(&name)));
            }
        }
        assert!(
            sent.iter().all(|(_, role, to)| role == to),
            "(kind, the repo's role, sent to): {sent:?}"
        );
        let mut posted: Vec<String> = store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert)
            .map(|post| post.addressee)
            .collect();
        posted.sort();
        assert_eq!(posted, ["design", "design", "ops", "ops"]);
    }

    /// t-1598: a set `stall` or `churn`, one role or a list, wins over the
    /// role of the ticket's repo.
    #[test]
    fn a_set_stall_or_churn_wins_over_the_tickets_repos_role() {
        let (mut store, _) = store();
        let mut routing = routed("stall = \"pace\"\nchurn = [\"pace\", \"design\"]");
        routing.repo_roles = [("example/widgets".to_string(), "ops".to_string())].into();
        store.set_routing(routing).unwrap();
        let t = ticket(&store, "a", &[]).id;
        for (kind, to) in [("stall", &["pace"][..]), ("churn", &["pace", "design"])] {
            let before = store.posts_since(Timestamp(0)).unwrap().len();
            let name = format!("{kind}:{t}");
            store.condition_open(&name, None).unwrap();
            assert!(store.condition_alert(&name, 0, None).unwrap());
            let posts = store.posts_since(Timestamp(0)).unwrap();
            let sent: Vec<&str> = posts[before..]
                .iter()
                .map(|post| post.addressee.as_str())
                .collect();
            assert_eq!(sent, to, "{kind}");
        }
    }

    /// t-1598: an alert open when a reload unsets its key stays with the
    /// role it was posted to: it ends in that thread, and the repo's role
    /// hears nothing.
    #[test]
    fn an_alert_open_when_its_key_is_unset_ends_in_its_own_thread() {
        for kind in ["stall", "churn"] {
            let (mut store, _) = store();
            store
                .set_routing(routed(&format!("{kind} = \"pace\"")))
                .unwrap();
            let t = ticket(&store, "a", &[]).id;
            let name = format!("{kind}:{t}");
            store.condition_open(&name, None).unwrap();
            assert!(store.condition_alert(&name, 0, None).unwrap());
            let mut routing = routed("");
            routing.repo_roles = [("example/widgets".to_string(), "ops".to_string())].into();
            store.set_routing(routing).unwrap();
            assert_eq!(store.condition_role(&name), "ops", "the reload took");
            // A later pass finds it already alerted.
            assert!(!store.condition_alert(&name, 0, None).unwrap());
            assert_eq!(open_alerts(&store, &["pace"]), [true]);
            assert!(store.condition_close(&name).unwrap());
            assert_eq!(open_alerts(&store, &["pace"]), [false]);
            assert_eq!(posts_to(&store, "pace").len(), 2, "the alert and its end");
            assert!(posts_to(&store, "ops").is_empty(), "{kind}");
        }
    }

    #[test]
    fn a_condition_with_two_holders_closes_when_both_have_released() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        store.condition_hold("ci-queued:r", a).unwrap();
        store.condition_hold("ci-queued:r", b).unwrap();
        assert!(
            store
                .condition_alert("ci-queued:r", 0, Some("down"))
                .unwrap()
        );

        // The first release keeps the condition open and is kept.
        assert!(!store.condition_release("ci-queued:r", a).unwrap());
        assert_eq!(posts_to(&store, "owner").len(), 1);
        // The second finds one holder, not two, and closes with the note.
        assert!(store.condition_release("ci-queued:r", b).unwrap());
        let posts = posts_to(&store, "owner");
        assert_eq!(posts.len(), 2);
        assert!(super::super::resolves(&posts[1]), "{posts:?}");
        assert_eq!(posts[1].reply_to, Some(posts[0].id));
        assert_eq!(
            posts[1].body,
            "Yard is no longer waiting on the queued CI for r"
        );
        // A later occurrence is a new condition and alerts again.
        store.condition_hold("ci-queued:r", a).unwrap();
        assert!(
            store
                .condition_alert("ci-queued:r", 0, Some("down again"))
                .unwrap()
        );
    }

    /// models.md M6: the `fit:<step>` alert names each host. The post
    /// redactor masks configured host names in every other post.
    #[test]
    fn the_fit_alert_names_the_hosts_the_post_redactor_would_mask() {
        let (store, _) = store();
        let store = store.with_redactor(crate::values::redact::Known::new(
            vec![],
            None,
            vec!["lane-host".to_string()],
        ));
        let a = ticket(&store, "a", &[]).id;
        let detail = "lane-host: review: codex (this host refuses harness codex)";
        store.condition_hold("fit:review", a).unwrap();
        assert!(
            store
                .condition_alert("fit:review", 0, Some(detail))
                .unwrap()
        );
        let alerts = posts_to(&store, "switchyard");
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(whole(&alerts[0]).contains(detail), "{}", whole(&alerts[0]));

        // Any other post still has the host masked, including the next
        // one the alert's own write made.
        let note = store
            .new_post(&crate::store::posts::NewPost {
                sender: "owner".to_string(),
                addressee: Some("all".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "see lane-host".to_string(),
            })
            .unwrap();
        assert_eq!(note.body, "see [host]");
        // The clearing note names no host and closes the topic.
        assert!(store.condition_release("fit:review", a).unwrap());
    }

    #[test]
    fn host_alerts_and_their_clearing_name_the_host_as_people_see_it() {
        crate::store::testing::name_host("alert-host", "roundhouse-8");
        for name in [
            "host:alert-host",
            "host:alert-host:harness",
            "host:alert-host:placement",
        ] {
            let alert = alert_body(name, 5, 1, None);
            let cleared = clearing_note(name, 5);
            // The `Wait <name>:` line keeps the condition's own name.
            for text in [alert, cleared] {
                let said = text.replace(name, "");
                assert!(said.contains("roundhouse-8"), "{text}");
                assert!(!said.contains("alert-host"), "{text}");
            }
        }
    }

    #[test]
    fn each_condition_reaches_its_role() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        for name in [
            "github",
            "github:r",
            "host:h",
            "main:example/widgets",
            "ci:r",
            "ci-queued:r",
        ] {
            store.condition_hold(name, a).unwrap();
            // A red main's alert waits for the checks it names.
            if name == "main:example/widgets" {
                assert!(!store.condition_alert(name, 0, None).unwrap(), "{name}");
            }
            // A host's wait raises no alert: worker.md's host alert covers
            // it (D-341-1).
            if name == "host:h" {
                assert!(!store.condition_alert(name, 0, None).unwrap(), "{name}");
                continue;
            }
            let detail = (name == "main:example/widgets").then_some("Failed: ci.");
            assert!(store.condition_alert(name, 0, detail).unwrap(), "{name}");
        }
        let names = |to: &str| -> Vec<String> {
            posts_to(&store, to)
                .into_iter()
                .map(|post| post.body.split(':').take(2).collect::<Vec<_>>().join(":"))
                .collect()
        };
        assert_eq!(names("switchyard").len(), 1, "{:?}", names("switchyard"));
        // `ci:r` goes to the repo's role, which this store's routing has as
        // its triage role.
        assert_eq!(names("surveyor"), ["Wait ci:r"]);
        assert_eq!(names("flywheel").len(), 2, "{:?}", names("flywheel"));
        assert_eq!(names("owner").len(), 2, "{:?}", names("owner"));
        // The `github` alert goes to flywheel as well; each note replies to
        // the alert its role was sent.
        let github = |to: &str| {
            posts_to(&store, to)
                .into_iter()
                .filter(|post| post.body.starts_with("Wait github: "))
                .collect::<Vec<_>>()
        };
        assert_eq!(github("flywheel").len(), 1);
        store.condition_release("github", a).unwrap();
        for to in ["switchyard", "flywheel"] {
            let posts = github(to);
            assert_eq!(posts.len(), 2, "{posts:?}");
            assert_eq!(posts[1].reply_to, Some(posts[0].id), "{to}");
        }
        let opened = store.open_conditions().unwrap();
        let roles: Vec<(&str, &str)> = opened
            .iter()
            .map(|open| (open.name.as_str(), open.role.as_str()))
            .collect();
        assert!(
            roles.contains(&("main:example/widgets", "flywheel")),
            "{roles:?}"
        );
        assert!(roles.contains(&("github:r", "switchyard")), "{roles:?}");
    }

    #[test]
    fn a_condition_closed_before_its_alert_writes_nothing() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        store.condition_hold("github", a).unwrap();
        clock.advance(std::time::Duration::from_secs(10 * 60));
        assert!(!store.condition_alert("github", 30, None).unwrap());
        assert!(store.condition_release("github", a).unwrap());
        assert!(posts_to(&store, "switchyard").is_empty());
        assert!(store.open_conditions().unwrap().is_empty());
    }

    #[test]
    fn a_set_condition_counts_its_tickets_and_names_its_detail() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        store
            .condition_set("main:example/widgets", &[a, b], Some("Failed: ci (run 7)"))
            .unwrap();
        clock.advance(std::time::Duration::from_secs(31 * 60));
        assert_eq!(store.alert_due_conditions(30).unwrap(), 1);
        assert_eq!(store.alert_due_conditions(30).unwrap(), 0);
        let alert = &posts_to(&store, "flywheel")[0];
        assert!(whole(alert).contains("2 tickets"), "{}", whole(alert));
        assert!(whole(alert).contains("ci (run 7)"), "{}", whole(alert));
        assert!(store.condition_close("main:example/widgets").unwrap());
        assert!(!store.condition_close("main:example/widgets").unwrap());
        let posts = posts_to(&store, "flywheel");
        assert_eq!(posts.len(), 2);
        // t-1194: the clearing line resolves the alert's own thread, never a
        // new root.
        assert!(super::super::resolves(&posts[1]), "{posts:?}");
        assert_eq!(posts[1].reply_to, Some(posts[0].id));
        assert!(
            posts[1].body.contains("cleared after 31 minutes"),
            "{}",
            posts[1].body
        );
    }

    /// D-164-1: a host's harness wait names each holder's step, alerts
    /// switchyard once with the host, the steps and the count, drops a
    /// holder's line when it lets go, and clears with a note.
    #[test]
    fn a_harness_wait_names_each_tickets_step_and_alerts_switchyard_once() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let name = harness_condition("mac");
        assert_eq!(harness_host(&name), Some("mac"));
        assert_eq!(harness_host("host:mac:disk"), None);
        store
            .harness_hold(&name, a, "build", Tier::Normal, &[])
            .unwrap();
        store
            .harness_hold(&name, b, "review", Tier::Deep, &[])
            .unwrap();
        store
            .harness_hold(&name, a, "build", Tier::Normal, &[])
            .unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert_eq!(open[0].tickets, [a, b]);
        assert_eq!(open[0].role, "switchyard");
        assert_eq!(
            open[0].detail.as_deref(),
            Some(format!("{a} at build; {b} at review").as_str())
        );
        clock.advance(std::time::Duration::from_secs(31 * 60));
        assert_eq!(store.alert_due_conditions(30).unwrap(), 1);
        assert_eq!(store.alert_due_conditions(30).unwrap(), 0);
        let alert = &posts_to(&store, "switchyard")[0];
        for part in [
            "Wait host:mac:harness: no harness entry for the step",
            "mac can run no harness entry",
            "2 tickets wait on it",
            &format!("{a} at build; {b} at review"),
        ] {
            assert!(whole(alert).contains(part), "{part}: {}", whole(alert));
        }
        // One lets go: its line goes, and the condition stays open.
        assert!(!store.condition_release(&name, a).unwrap());
        let open = store.open_conditions().unwrap();
        assert_eq!(
            open[0].detail.as_deref(),
            Some(format!("{b} at review").as_str())
        );
        assert!(store.condition_release(&name, b).unwrap());
        let posts = posts_to(&store, "switchyard");
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[1].reply_to, Some(posts[0].id));
        assert!(
            posts[1]
                .body
                .contains("Every ticket marked for mac has a harness entry it can run"),
            "{}",
            posts[1].body
        );
    }

    /// A row from before D-148-1 has no role: its `ci:<repo>` is the GitHub
    /// outage, read and released as `github:<repo>`.
    #[test]
    fn an_old_outage_row_is_read_as_github_repo() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        store
            .conn
            .execute(
                "INSERT INTO conditions (key, opened_at) VALUES ('ci:r', 0)",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO condition_holders (key, ticket) VALUES ('ci:r', ?1)",
                [a.0],
            )
            .unwrap();
        let open = store.open_conditions().unwrap();
        assert_eq!(open[0].name, "github:r");
        assert_eq!(open[0].role, "switchyard");
        // A head-checks wait opens beside it, and neither rewrites the other.
        let b = ticket(&store, "b", &[]).id;
        store.condition_hold("ci:r", b).unwrap();
        assert!(store.condition_alert("ci:r", 0, Some("stuck")).unwrap());
        let names: Vec<(String, Vec<TicketId>)> = store
            .open_conditions()
            .unwrap()
            .into_iter()
            .map(|open| (open.name, open.tickets))
            .collect();
        assert_eq!(
            names,
            [
                ("github:r".to_string(), vec![a]),
                ("ci:r".to_string(), vec![b])
            ]
        );
        assert_eq!(posts_to(&store, "surveyor").len(), 1);
        // The outage holds and releases the old row; the checks wait stays.
        assert_eq!(store.condition_hold("github:r", a).unwrap(), Timestamp(0));
        assert!(store.condition_release("github:r", a).unwrap());
        let open = store.open_conditions().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].name, "ci:r");
        // With the old row gone, the same name still finds its own row.
        assert!(store.condition_release("ci:r", b).unwrap());
        assert!(store.open_conditions().unwrap().is_empty());
    }

    /// A pass that waited on an outage and got past it closes it for every
    /// holder; a ticket that held nothing closes nothing.
    #[test]
    fn a_holder_that_gets_past_closes_the_condition_for_all() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let other = ticket(&store, "o", &[]).id;
        store.condition_hold("github", a).unwrap();
        store.condition_hold("github", b).unwrap();
        clock.advance(std::time::Duration::from_secs(40 * 60));
        assert!(store.condition_alert("github", 30, None).unwrap());
        assert!(!store.condition_clear("github", other).unwrap());
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        assert!(store.condition_clear("github", a).unwrap());
        assert!(store.open_conditions().unwrap().is_empty());
        assert_eq!(posts_to(&store, "switchyard").len(), 2);
    }

    /// F-1245: a reason a holder gave goes with the holder: a family reason
    /// stays while its ticket holds the condition and not after it lets go.
    #[test]
    fn a_quota_condition_names_only_the_reasons_of_the_tickets_that_hold_it() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        store.quota_depleted("p-x", Timestamp(10_000_000)).unwrap();
        let out = store.quota_view(&Default::default()).unwrap().held["p-x"].clone();
        let family = "family f wrote the change".to_string();
        let name = "quota:review";
        store
            .quota_keep(name, &[(a, vec![family.clone()])], |_| true)
            .unwrap();
        store
            .quota_keep(name, &[(b, vec![out.clone()])], |_| true)
            .unwrap();
        let detail = |store: &Store| {
            let open = store.open_conditions().unwrap();
            open[0].detail.clone().unwrap_or_default()
        };
        assert!(detail(&store).contains(&family), "{}", detail(&store));
        assert!(detail(&store).contains(&out), "{}", detail(&store));

        assert!(!store.condition_release(name, a).unwrap());

        assert!(!detail(&store).contains("family f"), "{}", detail(&store));
        assert!(detail(&store).contains(&out), "{}", detail(&store));
        // A pass that waits again replaces its own reasons only.
        store.quota_keep(name, &[(b, vec![])], |_| true).unwrap();
        assert_eq!(detail(&store), "");
    }

    /// t-352: two holders waiting on different providers. The alert names
    /// each provider with its reset and the ticket waiting on it, and the
    /// condition still names both after either one's pass runs again.
    #[test]
    fn a_quota_alert_names_every_holders_providers_whichever_pass_runs_last() {
        let (store, clock) = store();
        let small = ticket(&store, "small", &[]).id;
        let deep = ticket(&store, "deep", &[]).id;
        store.quota_depleted("p-x", Timestamp(10_000_000)).unwrap();
        store.quota_depleted("p-y", Timestamp(20_000_000)).unwrap();
        let out = store.quota_view(&Default::default()).unwrap().held;
        let (x, y) = (out["p-x"].clone(), out["p-y"].clone());
        let name = "quota:build";
        let both = format!("Out: {x} ({small}); {y} ({deep}).");
        let detail = |store: &Store| store.open_conditions().unwrap()[0].detail.clone();

        store
            .quota_keep(name, &[(small, vec![x.clone()])], |_| true)
            .unwrap();
        store
            .quota_keep(name, &[(deep, vec![y.clone()])], |_| true)
            .unwrap();
        assert_eq!(detail(&store).as_deref(), Some(both.as_str()));

        clock.advance(std::time::Duration::from_secs(40 * 60));
        assert!(store.condition_alert(name, 30, None).unwrap());
        let alerts = posts_to(&store, "flywheel");
        let body = &whole(alerts.last().unwrap());
        for named in [&x, &y, "until", &small.to_string(), &deep.to_string()] {
            assert!(body.contains(named), "{body}");
        }

        for (id, why) in [(small, &x), (deep, &y), (small, &x)] {
            store
                .quota_keep(name, &[(id, vec![why.clone()])], |_| true)
                .unwrap();
            assert_eq!(detail(&store).as_deref(), Some(both.as_str()));
        }
    }

    /// t-352 review: a reset moved after the last pass and before the alert
    /// is posted is the one the alert names.
    #[test]
    fn a_quota_alert_names_the_reset_as_it_stands_when_posted() {
        let (store, clock) = store();
        let small = ticket(&store, "small", &[]).id;
        store.quota_depleted("p-x", Timestamp(10_000_000)).unwrap();
        let old = store.quota_view(&Default::default()).unwrap().held["p-x"].clone();
        let name = "quota:build";
        store
            .quota_keep(name, &[(small, vec![old.clone()])], |_| true)
            .unwrap();
        store.quota_depleted("p-x", Timestamp(30_000_000)).unwrap();
        let now = store.quota_view(&Default::default()).unwrap().held["p-x"].clone();
        assert_ne!(now, old);

        clock.advance(std::time::Duration::from_secs(40 * 60));
        assert!(store.condition_alert(name, 30, None).unwrap());

        let alerts = posts_to(&store, "flywheel");
        let body = &whole(alerts.last().unwrap());
        assert!(body.contains(&format!("{now} ({small})")), "{body}");
        assert!(!body.contains(&old), "{body}");
    }

    /// t-352 review: a provider still out with a new reset keeps its holder
    /// in the detail, written with the reset it has now; a provider whose
    /// name begins another's is not taken for it.
    #[test]
    fn a_quota_detail_keeps_a_holder_whose_provider_reset_moved() {
        let (store, _) = store();
        let small = ticket(&store, "small", &[]).id;
        let deep = ticket(&store, "deep", &[]).id;
        store.quota_depleted("p", Timestamp(10_000_000)).unwrap();
        store.quota_depleted("p-y", Timestamp(20_000_000)).unwrap();
        let out = store.quota_view(&Default::default()).unwrap().held;
        let name = "quota:build";
        store
            .quota_keep(name, &[(small, vec![out["p"].clone()])], |_| true)
            .unwrap();
        store.quota_depleted("p", Timestamp(30_000_000)).unwrap();
        store
            .quota_keep(name, &[(deep, vec![out["p-y"].clone()])], |_| true)
            .unwrap();

        let now = store.quota_view(&Default::default()).unwrap().held;
        assert_ne!(now["p"], out["p"]);
        let detail = store.open_conditions().unwrap()[0].detail.clone();
        assert_eq!(
            detail.as_deref(),
            Some(format!("Out: {} ({small}); {} ({deep}).", now["p"], now["p-y"]).as_str())
        );
    }

    #[test]
    fn the_conditions_a_ticket_is_held_by_are_its_own_oldest_first() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        store
            .condition_set("main:example/widgets", &[a, b], None)
            .unwrap();
        clock.advance(std::time::Duration::from_secs(1));
        store.condition_set("disk", &[a], None).unwrap();
        clock.advance(std::time::Duration::from_secs(1));
        store.condition_set("other", &[b], None).unwrap();
        assert_eq!(
            store.conditions_held(a).unwrap(),
            ["main:example/widgets", "disk"]
        );
        assert_eq!(
            store.conditions_held(b).unwrap(),
            ["main:example/widgets", "other"]
        );
    }
}
