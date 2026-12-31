//! The alerts a role acts on (console-api.md Amendment 15): the cards
//! `yardd` once sent the owner go to the role `[alerts]` names, and reach
//! the owner only when the role cannot or does not take them.
//!
//! An alert to a role is the root of a topic of `yardd` and the role. The
//! owner gets one card per alert, at most, three ways: the role hands it on
//! (`yard alert hand`), the role is not there when it is due, or the role
//! goes quiet past `[alerts] owner_after_minutes`. The card is the one
//! Amendment 14 gives, its "what it means" opening with why it came.

pub(crate) mod batches;
mod current;
mod failing;
mod owner_pass;
mod presence;
pub(super) mod writes_list;

pub(crate) use failing::STILL_FAILING;

use rusqlite::{OptionalExtension, params};

use super::cards::{Card, POST_MAX_BYTES, cap, duration_words};
use super::commitments::YARDD;
use super::posts::{OWNER, Post, PostKind};
use super::{Labels, Store, StoreError};
use crate::values::ids::TicketId;

/// How long after a `yard wait` returns its name still counts as connected
/// (parks.md section 4).
const WAIT_GRACE_MS: i64 = 60_000;

/// An `away` that stands for every address: a host's worker has not
/// connected since `yardd` started, so which waiters are on it is not known.
pub(crate) const ANY_REMOTE: &str = "*";

/// The six alerts a role acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertKind {
    /// A host is down (worker.md section 5).
    Host,
    /// GitHub does not answer for a repo.
    GithubRepo,
    /// A required check has been queued too long.
    CiQueued,
    /// A role reached its day's token cap.
    TokenCap,
    /// An activation ended badly twice.
    ActivationFailed,
    /// A park nobody acted on, sent to the taker's backup (parks.md
    /// section 4).
    StalePark,
}

impl AlertKind {
    pub(crate) fn word(self) -> &'static str {
        match self {
            AlertKind::Host => "host",
            AlertKind::GithubRepo => "github_repo",
            AlertKind::CiQueued => "ci_queued",
            AlertKind::TokenCap => "token_cap",
            AlertKind::ActivationFailed => "activation_failed",
            AlertKind::StalePark => "stale_park",
        }
    }

    /// The roles `[alerts]` sends it to: the first takes it, the rest get
    /// a copy.
    pub(crate) fn roles(
        self,
        alerts: &crate::values::routing::Alerts,
    ) -> &crate::values::authority::RoleList {
        match self {
            AlertKind::Host => &alerts.host,
            AlertKind::GithubRepo => &alerts.github_repo,
            AlertKind::CiQueued => &alerts.ci_queued,
            AlertKind::TokenCap => &alerts.token_cap,
            // A stale park's backup is found as a failed role's is.
            AlertKind::ActivationFailed | AlertKind::StalePark => &alerts.activation_failed,
        }
    }

    /// Whether only `yardd` ends it. A failed activation's role closes it,
    /// or runs well again; a stale park's backup closes it with a reason.
    fn end_seen(word: &str) -> bool {
        word != AlertKind::ActivationFailed.word() && word != AlertKind::StalePark.word()
    }
}

/// One alert to raise.
#[derive(Debug, Clone)]
pub(crate) struct Raise {
    pub(crate) kind: AlertKind,
    /// The cause, by which the alert is ended: `host <name>`, a condition's
    /// name, a token cap's day, a failed activation's subject.
    pub(crate) key: String,
    /// The owner's card, by Amendment 14's table, unkeyed. The role's post
    /// is the same card less the lines written to the owner. Where it calls
    /// a role by its label it is built with [`Labels::marks`]: it is worded
    /// when each post is written, with ids for a role and the display names
    /// of that moment for the owner.
    pub(crate) card: Card,
    pub(crate) ticket: Option<TicketId>,
    /// The role the card is about, when it is about one; for a stale park,
    /// the taker, whose backup takes it.
    pub(crate) subject: Option<String>,
    /// For a host's alert, the address its worker connected from: a
    /// `yard wait` from there does not count as connected. [`ANY_REMOTE`]
    /// when that address is not known (no worker of the host has connected
    /// since `yardd` started): then no `yard wait` from an address counts.
    pub(crate) away: Option<String>,
}

/// A stored alert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleAlert {
    pub id: i64,
    pub(crate) kind: String,
    pub(crate) key: String,
    pub(crate) role: String,
    pub(crate) ticket: Option<TicketId>,
    /// The role's alert, the root of its topic; `None` when the owner got
    /// the card at once.
    pub(crate) post: Option<i64>,
    /// The owner's card, once there is one.
    pub(crate) owner: Option<i64>,
    pub(crate) handed_by: Option<String>,
    pub(crate) at: i64,
    pub(crate) ended_at: Option<i64>,
}

/// The opening line of the owner's card when the role it would name is not
/// set up.
const NO_ROLE: &str = "No role is set up for this.";

const ROW: &str = "id, kind, key, role, ticket, post, owner, handed_by, at, ended_at";

fn row_alert(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoleAlert> {
    Ok(RoleAlert {
        id: row.get(0)?,
        kind: row.get(1)?,
        key: row.get(2)?,
        role: row.get(3)?,
        ticket: row.get::<_, Option<i64>>(4)?.map(TicketId),
        post: row.get(5)?,
        owner: row.get(6)?,
        handed_by: row.get(7)?,
        at: row.get(8)?,
        ended_at: row.get(9)?,
    })
}

/// The role's card: the owner's less the lines written to the owner, its
/// controls and its "Nothing is needed" line, with roles' ids.
fn role_card(card: &Card) -> Card {
    Card {
        act: Vec::new(),
        controls: Vec::new(),
        ..card.worded(&Labels::default())
    }
}

impl Store {
    /// Raise `raise`: to its role, or at once to the owner when the role is
    /// what the card is about or cannot be reached. Nothing when an alert
    /// for the same cause is open. Returns the post written.
    pub(crate) fn raise_alert(&self, raise: Raise) -> Result<Option<Post>, StoreError> {
        let host = self.role_default_host(raise.subject.as_deref().unwrap_or(""))?;
        self.raise_alert_on(raise, &host)
    }

    /// An activation failure uses its immutable execution host, not a role's
    /// default which may have changed since it was queued.
    pub(crate) fn raise_alert_on(
        &self,
        raise: Raise,
        host: &str,
    ) -> Result<Option<Post>, StoreError> {
        if let Some(ticket) = raise.ticket {
            let repo = self.ticket(ticket)?.repo;
            if self.repo_access_only(&repo) {
                return Ok(None);
            }
        }
        self.joined(|| {
            if raise.kind == AlertKind::ActivationFailed && self.activations_held_on(host)? {
                return Ok(None);
            }
            if self.open_alert(&raise.key)?.is_some() {
                return Ok(None);
            }
            let roles = raise.kind.roles(&self.routing.alerts);
            let (role, copies) = self.alert_taker(&raise, roles);
            let labels = self.labels()?;
            let opening = match raise.subject.as_deref() == Some(role.as_str()) {
                true if raise.kind == AlertKind::StalePark => Some(format!(
                    "{} has no backup role to take this first.",
                    labels.start(&role)
                )),
                true => Some(format!(
                    "This is about {}, which would have had it.",
                    labels.label(&role)
                )),
                false if !self.reachable(&role, raise.away.as_deref())? => Some(format!(
                    "{} would have had this and is not running.",
                    labels.start(&role)
                )),
                false => None,
            };
            let opening = opening.map(|opening| self.opening_about(&role, opening));
            self.conn.execute(
                "INSERT INTO role_alerts (kind, key, role, ticket, card, at, away)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    raise.kind.word(),
                    raise.key,
                    role,
                    raise.ticket.map(|ticket| ticket.0),
                    serde_json::to_string(&raise.card)?,
                    self.now().0,
                    raise.away,
                ],
            )?;
            let id = self.conn.last_insert_rowid();
            // An alert the owner has at once has no role thread, so it has
            // its own card and is not a line of a batch.
            let post = match opening {
                Some(opening) => self.owner_card_of(id, &opening, None)?,
                None => {
                    let card = role_card(&raise.card).keyed(&raise.key);
                    let post =
                        self.write_card(PostKind::Alert, &role, raise.ticket, None, &card)?;
                    self.conn.execute(
                        "UPDATE role_alerts SET post = ?2 WHERE id = ?1",
                        params![id, post.id],
                    )?;
                    post
                }
            };
            // The roles after the first get the role's card as it is, each a
            // topic of its own that the alert's end closes.
            for to in &copies {
                let card = role_card(&raise.card).keyed(&raise.key);
                let copy = self.write_card(PostKind::Alert, to, raise.ticket, None, &card)?;
                self.keep_alert_copy(&raise.key, copy.id)?;
            }
            Ok(Some(post))
        })
    }

    /// The role that takes `raise`, and the roles that get a copy. The
    /// first role of `roles` takes it, the rest get copies; but a role's
    /// failed-twice alert never goes to that role (t-1156, D-1156-1). It
    /// goes to the role's backup ([`Store::backup_of`]), and the failing
    /// role gets no copy. A stale park goes to its taker's backup, with no
    /// copy. With no backup the taker stays the role itself, so the owner
    /// has it at once.
    fn alert_taker(
        &self,
        raise: &Raise,
        roles: &crate::values::authority::RoleList,
    ) -> (String, Vec<String>) {
        let first = roles.first();
        if let (AlertKind::StalePark, Some(taker)) = (raise.kind, raise.subject.as_deref()) {
            let backup = self.backup_of(taker).unwrap_or_else(|| taker.to_string());
            return (backup, Vec::new());
        }
        let failing = match (raise.kind, raise.subject.as_deref()) {
            (AlertKind::ActivationFailed, Some(subject)) if subject == first => subject,
            _ => return (first.to_string(), roles.rest().to_vec()),
        };
        let Some(taker) = self.backup_of(failing) else {
            return (first.to_string(), roles.rest().to_vec());
        };
        let copies = (roles.names().iter())
            .filter(|name| name.as_str() != failing && **name != taker)
            .cloned()
            .collect();
        (taker, copies)
    }

    /// The role a card to the owner names where it would name `named`:
    /// `named` when it is set up (it has a table in `[roles]` or
    /// `roles.d`), else the first set-up role in name order that is not
    /// `except`. None when there is no such role (D-1765-1).
    pub(crate) fn set_up_role(&self, named: &str, except: Option<&str>) -> Option<String> {
        let set_up = &self.routing.set_up;
        (set_up.iter().find(|role| *role == named))
            .or_else(|| set_up.iter().find(|role| Some(role.as_str()) != except))
            .cloned()
    }

    /// `opening`, the line of the owner's card that names `role`; when
    /// `role` is not set up, the line that says so instead.
    pub(in crate::store) fn opening_about(&self, role: &str, opening: String) -> String {
        match self.routing.set_up.iter().any(|name| name == role) {
            true if role == "chief" && self.chief.as_deref() == Some(role) => {
                format!("{opening} Run yard-chief on the home for help.")
            }
            true => opening,
            false => NO_ROLE.to_string(),
        }
    }

    /// The role that takes what `role` cannot (D-1156-1): its ratifier when
    /// it has one other than itself, else the first role of `[alerts]
    /// activation_failed` that is not it.
    pub(in crate::store) fn backup_of(&self, role: &str) -> Option<String> {
        (self.routing.ratifiers.get(role))
            .filter(|ratifier| ratifier.as_str() != role)
            .or_else(|| {
                (self.routing.alerts.activation_failed.names().iter())
                    .find(|name| name.as_str() != role)
            })
            .cloned()
    }

    /// Post `post` is a copy of the alert for cause `key`.
    pub(super) fn keep_alert_copy(&self, key: &str, post: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO alert_copies (key, post) VALUES (?1, ?2)",
            params![key, post],
        )?;
        Ok(())
    }

    /// The posts of the copies written for the alert of cause `key`, as
    /// `[alerts]` named their roles when it was raised.
    pub(super) fn alert_copies(&self, key: &str) -> Result<Vec<i64>, StoreError> {
        Ok(self
            .conn
            .prepare("SELECT post FROM alert_copies WHERE key = ?1 ORDER BY post")?
            .query_map([key], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Close each open copy of the alert of cause `key` with `text`, and
    /// forget them.
    fn close_alert_copies(&self, key: &str, text: &str) -> Result<(), StoreError> {
        for copy in self.alert_copies(key)? {
            self.close_if_open(copy, text)?;
        }
        self.conn
            .execute("DELETE FROM alert_copies WHERE key = ?1", [key])?;
        Ok(())
    }

    /// End repo automation alerts, including cards retained on closed tickets.
    pub(crate) fn end_repo_alerts(&self, repo: &str, text: &str) -> Result<(), StoreError> {
        let tickets = self
            .conn
            .prepare(
                "SELECT DISTINCT t.id FROM tickets t
                 WHERE t.repo = ?1 AND (
                   EXISTS (SELECT 1 FROM role_alerts a WHERE a.ticket = t.id AND a.ended_at IS NULL)
                   OR EXISTS (SELECT 1 FROM posts p WHERE p.ticket = t.id AND p.sender = 'yardd'
                              AND p.kind = 'alert' AND (p.topic IS NULL OR p.topic = p.id)))",
            )?
            .query_map([repo], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for ticket in tickets {
            self.end_ticket_alerts(TicketId(ticket), text)?;
        }
        Ok(())
    }

    /// End ticket-bound automation alerts without changing the retained ticket.
    pub(crate) fn end_ticket_alerts(&self, ticket: TicketId, text: &str) -> Result<(), StoreError> {
        let keys = self
            .conn
            .prepare("SELECT DISTINCT key FROM role_alerts WHERE ticket = ?1 AND ended_at IS NULL")?
            .query_map([ticket.0], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for key in keys {
            self.end_alerts(&key, text)?;
        }
        self.resolve_second_reviews(ticket, None, text)?;
        let roots = self
            .conn
            .prepare(
                "SELECT id FROM posts WHERE ticket = ?1 AND sender = 'yardd' AND kind = 'alert'
             AND (topic IS NULL OR topic = id)",
            )?
            .query_map([ticket.0], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for root in roots {
            self.close_if_open(root, text)?;
        }
        Ok(())
    }

    /// The alert for cause `key` that has not ended, if any.
    pub fn open_alert(&self, key: &str) -> Result<Option<RoleAlert>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {ROW} FROM role_alerts WHERE key = ?1 AND ended_at IS NULL
                     ORDER BY id DESC LIMIT 1"
                ),
                [key],
                row_alert,
            )
            .optional()?)
    }

    /// The alert whose role's post is `post`, ended or not.
    pub(crate) fn alert_of_post(&self, post: i64) -> Result<Option<RoleAlert>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {ROW} FROM role_alerts WHERE post = ?1"),
                [post],
                row_alert,
            )
            .optional()?)
    }

    /// The alert the owner's card `card` was made from.
    fn alert_of_card(&self, card: i64) -> Result<Option<RoleAlert>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {ROW} FROM role_alerts WHERE owner = ?1"),
                [card],
                row_alert,
            )
            .optional()?)
    }

    /// Whether `role` can be reached: it is present ([`Store::present`]; a
    /// `yard wait` from `away` does not count), or an activation can start
    /// for it.
    pub(crate) fn reachable(&self, role: &str, away: Option<&str>) -> Result<bool, StoreError> {
        Ok(self.present(role, away)? || self.can_start(role)?)
    }

    /// Whether an activation of `role` can start now on a post from
    /// `yardd`: the job runner is there ([`Store::set_runner_up`]), it has
    /// activations on and a `max_tokens_per_day` it is under, and none of
    /// its activations ended badly twice and was left unrestarted (a role
    /// closing the failed alert is not a restart). A role
    /// with no cap may not be started by `yardd`.
    pub(crate) fn can_start(&self, role: &str) -> Result<bool, StoreError> {
        if !self.runner_up.get() || self.activations_held_on(&self.role_default_host(role)?)? {
            return Ok(false);
        }
        let prefix = super::activations::failed_prefix(role);
        let failed: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts
               WHERE kind = ?1 AND (ended_at IS NULL OR closed_by IS NOT NULL)
                 AND substr(key, 1, length(?2)) = ?2)",
            params![AlertKind::ActivationFailed.word(), prefix],
            |row| row.get(0),
        )?;
        if failed {
            return Ok(false);
        }
        let Some(cap) = self
            .routing
            .activating
            .get(role)
            .and_then(|activating| activating.max_tokens_per_day)
        else {
            return Ok(false);
        };
        Ok(self.activation_tokens_today(role)? < cap)
    }

    /// Whether `name` has a `yard wait` open, or one that returned in the
    /// last 60 seconds, from anywhere but `away`.
    pub(crate) fn connected(&self, name: &str, away: Option<&str>) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM waiters WHERE name = ?1
               AND (closed_at IS NULL OR (closed_at >= ?2 AND NOT lost))
               AND (?3 IS NULL OR addr IS NULL OR (?3 <> ?4 AND addr <> ?3)))",
            params![name, self.now().0 - WAIT_GRACE_MS, away, ANY_REMOTE],
            |row| row.get(0),
        )?)
    }

    /// A `yard wait --for <name>` from `addr` (none for the service's own
    /// socket) opened. Returns its row, which [`Store::waiter_closed`]
    /// closes. Rows that closed past both the grace and `[alerts]
    /// present_minutes` are dropped: a later one still makes its role
    /// present.
    pub(crate) fn waiter_opened(&self, name: &str, addr: Option<&str>) -> Result<i64, StoreError> {
        self.joined(|| {
            let now = self.now().0;
            self.conn.execute(
                "DELETE FROM waiters WHERE closed_at IS NOT NULL AND closed_at < ?1",
                [now - WAIT_GRACE_MS.max(self.present_ms())],
            )?;
            self.conn.execute(
                "INSERT INTO waiters (name, addr, opened_at) VALUES (?1, ?2, ?3)",
                params![name, addr, now],
            )?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// The wait of row `id` returned.
    pub(crate) fn waiter_closed(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE waiters SET closed_at = ?2 WHERE id = ?1 AND closed_at IS NULL",
            params![id, self.now().0],
        )?;
        Ok(())
    }

    /// `yardd` started: the connection of each wait an earlier run left open
    /// is gone, so none counts as connected, not even for the grace after.
    pub(crate) fn waiters_reset(&self) -> Result<(), StoreError> {
        // The wait ended when `yardd` was last seen: a role's last wait
        // ended time stays in the store for `present_minutes`.
        self.conn.execute(
            "UPDATE waiters SET lost = 1,
               closed_at = MAX(opened_at, COALESCE((SELECT MAX(last_seen_at) FROM yardd_runs), 0))
             WHERE closed_at IS NULL",
            [],
        )?;
        Ok(())
    }

    /// Whether the owner-side runner is available. Production activations
    /// run locally in yardd, independently of any lane worker connection.
    /// A store that is never told reads it as up.
    pub(crate) fn set_runner_up(&self, up: bool) {
        self.runner_up.set(up);
    }

    /// Write the owner's card of alert `id`, its "what it means" opening
    /// with `opening`, and make `handed_by` a member of its topic. The card
    /// has the display names as they stand now, but the ids when a role
    /// handed it on: that role reads it too.
    fn owner_card_of(
        &self,
        id: i64,
        opening: &str,
        handed_by: Option<&str>,
    ) -> Result<Post, StoreError> {
        let (card, key, ticket, role_post): (String, String, Option<i64>, Option<i64>) =
            self.conn.query_row(
                "SELECT card, key, ticket, post FROM role_alerts WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
        let labels = match handed_by {
            Some(_) => Labels::default(),
            None => self.labels()?,
        };
        let mut card = serde_json::from_str::<Card>(&card)?.worded(&labels);
        card.means = match card.means.is_empty() {
            true => opening.to_string(),
            // Its own line: each keeps under the template's line width.
            false => format!("{opening}\n\n{}", card.means),
        };
        // The card's list went on in replies in the role's topic: the
        // owner's topic holds them too (D-527-1). The owner's text is
        // longer by the opening, so its list is laid out again for what
        // its detail now has room for.
        let mut more = match role_post {
            Some(root) => self.continuations(root)?,
            None => Vec::new(),
        };
        if let Some(list) = card.detail.as_deref().and_then(|detail| {
            writes_list::reflow(
                detail,
                &more,
                POST_MAX_BYTES.saturating_sub(card.held_len()),
            )
        }) {
            card.detail = Some(list.detail);
            more = list.more;
        }
        let post = self.write_card(
            PostKind::Alert,
            OWNER,
            ticket.map(TicketId),
            None,
            &card.keyed(&key),
        )?;
        self.continue_card(&post, &more)?;
        if let Some(role) = handed_by {
            self.subscribe(post.id, role)?;
        }
        self.conn.execute(
            "UPDATE role_alerts SET owner = ?2, handed_by = ?3 WHERE id = ?1",
            params![id, post.id, handed_by],
        )?;
        self.replay_work(id, &post)?;
        Ok(post)
    }

    /// `yard alert hand <post> --why <why>` by role `by`: the owner's card
    /// of the alert whose role's post is `post`, with `by`'s words first and
    /// `by` a member of its topic. Refused on any other post, on an alert
    /// whose cause has ended, and on one the owner already has.
    pub(crate) fn hand_alert(&self, post: i64, by: &str, why: &str) -> Result<Post, StoreError> {
        let why = why.trim();
        if why.is_empty() {
            return Err(StoreError::Board(
                "say why the owner should have it: --why <text>".into(),
            ));
        }
        if why.contains(['\n', '\r']) {
            return Err(StoreError::Board("--why is one line".into()));
        }
        if by == OWNER || !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::Board(format!(
                "{by} may not hand an alert on: only a configured role may"
            )));
        }
        self.joined(|| {
            let Some(alert) = self.alert_of_post(post)? else {
                return Err(StoreError::Board(format!(
                    "post {post} is not an alert a role hands on: only yardd's alert that a \
                     host is down, that GitHub does not answer for a repo, that a check is \
                     queued too long, that a role used its tokens, that an activation \
                     failed twice or that a park is stale is"
                )));
            };
            if alert.ended_at.is_some() {
                return Err(StoreError::Board(format!(
                    "the cause of alert {post} has ended: there is nothing to hand on"
                )));
            }
            if alert.owner.is_some() || self.day_alert_open(&alert)? {
                return Err(StoreError::Board(format!(
                    "the owner already has alert {post}"
                )));
            }
            self.owner_card_of(alert.id, &format!("{}: {why}", cap(by)), Some(by))
        })
    }

    /// The cause `key` ended: close the role's topic and the owner's card,
    /// each when it is open, with `text`. An alert the owner closed gets
    /// nothing written on it. Returns how many alerts ended.
    pub(crate) fn end_alerts(&self, key: &str, text: &str) -> Result<usize, StoreError> {
        self.joined(|| {
            let alerts: Vec<RoleAlert> = self
                .conn
                .prepare(&format!(
                    "SELECT {ROW} FROM role_alerts WHERE key = ?1 AND ended_at IS NULL"
                ))?
                .query_map([key], row_alert)?
                .collect::<Result<_, _>>()?;
            for alert in &alerts {
                self.conn.execute(
                    "UPDATE role_alerts SET ended_at = ?2 WHERE id = ?1",
                    params![alert.id, self.now().0],
                )?;
                for root in alert
                    .post
                    .into_iter()
                    .chain(self.owner_card_done(alert.owner)?)
                {
                    self.close_if_open(root, text)?;
                }
                self.close_alert_copies(&alert.key, text)?;
            }
            Ok(alerts.len())
        })
    }

    /// Close topic `root` from `yardd` with `text` when it is open, worded
    /// for who reads it ([`Store::worded_for`]).
    pub(super) fn close_if_open(&self, root: i64, text: &str) -> Result<(), StoreError> {
        if self.refuse_settled(root).is_ok() {
            self.resolve_topic(root, YARDD, Some(&self.worded_for(root, text)?))?;
        }
        Ok(())
    }

    /// The keys of the open alerts of `kind`.
    pub(crate) fn open_alert_keys(&self, kind: AlertKind) -> Result<Vec<String>, StoreError> {
        Ok(self
            .conn
            .prepare(
                "SELECT key FROM role_alerts WHERE kind = ?1 AND ended_at IS NULL ORDER BY id",
            )?
            .query_map([kind.word()], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// The owner's card of alert `id`, when it is still due: read under the
    /// write lock, so a reply, a hand-on or an end since the list was made
    /// decides it as it stands now. The owner pass reads the same opening.
    #[cfg(test)]
    pub(crate) fn quiet_card(&self, id: i64, minutes: u32) -> Result<Option<Post>, StoreError> {
        self.joined(|| match self.quiet_opening(id, minutes)? {
            Some(opening) => self.owner_card_of(id, &opening, None).map(Some),
            None => Ok(None),
        })
    }

    /// The opening line of the owner's card of alert `id` when it has gone
    /// quiet: its cause is open, the owner has no card of it, and its role
    /// has not written on it for `minutes`, counted from the alert or the
    /// role's last post on it, whichever is later.
    fn quiet_opening(&self, id: i64, minutes: u32) -> Result<Option<String>, StoreError> {
        let Some(alert) = self
            .conn
            .query_row(
                &format!(
                    "SELECT {ROW} FROM role_alerts
                         WHERE id = ?1 AND ended_at IS NULL AND owner IS NULL"
                ),
                [id],
                row_alert,
            )
            .optional()?
        else {
            return Ok(None);
        };
        let Some(root) = alert.post else {
            return Ok(None);
        };
        if alert.kind == AlertKind::StalePark.word() {
            return self.stale_park_quiet(&alert);
        }
        let last: Option<i64> = self.conn.query_row(
            "SELECT MAX(at) FROM posts WHERE topic = ?1 AND sender = ?2",
            params![root, alert.role],
            |row| row.get(0),
        )?;
        let now = self.now().0;
        let since = last.map_or(alert.at, |last| last.max(alert.at));
        if now - since < i64::from(minutes) * 60_000 {
            return Ok(None);
        }
        let role = self.labels()?.start(&alert.role);
        let had = duration_words(now - alert.at);
        let opening = match last {
            Some(last) => format!(
                "{role} has had this for {had} and last answered {} ago.",
                duration_words(now - last)
            ),
            None => format!("{role} has had this for {had} and has not answered."),
        };
        Ok(Some(self.opening_about(&alert.role, opening)))
    }

    /// Refuse `by`'s close of `root` while the fault it reports is open: a
    /// role's alert whose end `yardd` sees, and a wait condition's alert.
    /// The owner and `yardd` may close it.
    pub(super) fn check_alert_close(&self, root: &Post, by: &str) -> Result<(), StoreError> {
        if by == OWNER || by == YARDD || root.sender != YARDD || root.kind != PostKind::Alert {
            return Ok(());
        }
        let copy_of: Option<String> = self
            .conn
            .query_row(
                "SELECT key FROM alert_copies WHERE post = ?1",
                [root.id],
                |row| row.get(0),
            )
            .optional()?;
        let open_alert = match copy_of {
            Some(key) => self.open_alert(&key)?,
            None => self.alert_of_post(root.id)?,
        }
        .is_some_and(|alert| alert.ended_at.is_none() && AlertKind::end_seen(&alert.kind));
        let open_condition: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM conditions c JOIN posts a ON a.id = c.alert
               WHERE a.id = ?1 OR (a.sender = 'yardd' AND a.kind = 'alert' AND a.body = ?2))",
            params![root.id, root.body],
            |row| row.get(0),
        )?;
        match open_alert || open_condition {
            true => Err(StoreError::Board(format!(
                "the fault alert {} reports is still open: yardd closes it when it ends",
                root.id
            ))),
            false => Ok(()),
        }
    }

    /// `by` closed `root` with `text`. A role's close of its alert ends it,
    /// and closes the owner's card made from it with the same line.
    pub(super) fn alert_closed(
        &self,
        root: &Post,
        by: &str,
        text: Option<&str>,
    ) -> Result<(), StoreError> {
        if by == OWNER || by == YARDD {
            return Ok(());
        }
        // A role's close of a copy is a close of the alert it copies.
        let copy_of: Option<String> = self
            .conn
            .query_row(
                "SELECT key FROM alert_copies WHERE post = ?1",
                [root.id],
                |row| row.get(0),
            )
            .optional()?;
        let alert = match copy_of {
            Some(key) => self.open_alert(&key)?,
            None => self.alert_of_post(root.id)?,
        };
        let Some(alert) = alert else {
            return Ok(());
        };
        if alert.ended_at.is_some() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE role_alerts SET ended_at = ?2, closed_by = ?3 WHERE id = ?1",
            params![alert.id, self.now().0, by],
        )?;
        let line = text.filter(|text| !text.trim().is_empty()).map_or_else(
            || format!("{} closed this", Labels::marks().start(by)),
            str::to_string,
        );
        // The primary's topic, when a copy's holder closed the alert. A card
        // for several alerts closes with the last of them.
        let owner = self.owner_card_done(alert.owner)?;
        for root in alert.post.into_iter().chain(owner) {
            self.close_if_open(root, &line)?;
        }
        self.close_alert_copies(&alert.key, &line)?;
        Ok(())
    }

    /// The role that handed the owner's card `root` on, if one did.
    pub(super) fn handed_by(&self, root: i64) -> Result<Option<String>, StoreError> {
        Ok(self.alert_of_card(root)?.and_then(|alert| alert.handed_by))
    }
}

#[cfg(test)]
mod present_tests {
    use std::time::Duration;

    use crate::store::testing::store;

    /// console-api.md, Alerts a role acts on: a role is present for
    /// `present_minutes` (20) after its last `yard wait` ended.
    #[test]
    fn a_role_five_minutes_after_its_wait_ended_is_present() {
        let (store, clock) = store();
        let wait = store.waiter_opened("flywheel", None).unwrap();
        store.waiter_closed(wait).unwrap();
        clock.advance(Duration::from_secs(5 * 60));
        assert!(
            store.reachable("flywheel", None).unwrap(),
            "a role between two waits is present"
        );
    }
}
