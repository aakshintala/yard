//! A repo's status note (`docs/design/roles.md`, section 3, "The status
//! note"; t-1181, D-1181-1): the `status_notes` table, when a repo's note is
//! due, a note started on demand, and the facts pack its `status`
//! activation reads in place of any tool call.
//!
//! Holds: `status_notes` rows, the activity that makes a note due, the
//! refusals of `yard status --note`, the status channel's slug, the pack.
//!
//! Edit it for: what a facts pack holds, what counts as activity, the
//! schedule. The template the role writes to is `briefs/status.md`. The
//! pack's Cost section is `status_notes/cost.rs`; its merges and role's
//! actions are `status_notes/done.rs`; its running tickets and repeats are
//! `status_notes/failures.rs`; its byte limit is `status_notes/trim.rs`. The
//! run a role gets before its note is `status_notes/prep.rs`.

use rusqlite::{OptionalExtension, params};

use super::import::GATE_BODY;
use super::merge_holds::TICKET_MERGE_HOLD;
use super::parks::{Park, park_headline};
use super::posts::{OWNER, Post, PostKind, QuestionBody};
use super::works::NewWork;
use super::{Store, StoreError, Subject, SubjectKind};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::text::{cut, when};

mod cost;
mod done;
mod failures;
mod prep;
mod progress;
mod trim;

use done::Since;
use trim::{Kind, Line, Section, Why, fit};

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Repeats and the cost average look back this far.
const WEEK_MS: i64 = 7 * DAY_MS;
/// Bytes of a question's or alert's body in the pack.
const BODY_MAX: usize = 800;
/// A first note counts merges and the role's actions this far back.
const FIRST_LOOKBACK_MS: i64 = WEEK_MS;
/// Bytes of a park's cause, a hold's reason or a headline in the pack.
const LINE_MAX: usize = 200;
/// The times a ticket must stop or fail one way to be a repeat.
const REPEATS: i64 = 2;

/// One note `yardd` started for a repo: on schedule (`by` is `yardd`) or by
/// `yard status --note` (`by` is who ran it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusNote {
    pub(crate) id: i64,
    pub(crate) repo: String,
    pub(crate) role: String,
    pub(crate) by: String,
    pub(crate) at: Timestamp,
}

/// The newest event, post and ticket a note had seen when it was queued: the
/// boundary between the activity it consumed and what came after. Ids order
/// two rows of one millisecond, which their timestamps cannot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Through {
    pub(crate) event: i64,
    pub(crate) post: i64,
    pub(crate) ticket: i64,
}

/// The slug of `repo`'s status channel: its name after the owner, then
/// `-status`, as `yard-status` is for `<owner>/yard` (D-1181-1, 1).
pub(crate) fn status_slug(repo: &str) -> String {
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "repo-status".to_string()
    } else if !slug.starts_with(|c: char| c.is_ascii_lowercase()) {
        format!("repo-{slug}-status")
    } else {
        format!("{slug}-status")
    }
}

/// Fit a channel line to its byte limit without splitting UTF-8.
fn status_line(text: &str) -> String {
    if text.len() <= super::works::LINE_MAX_BYTES {
        return text.to_string();
    }
    let end = text
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|&i| i <= super::works::LINE_MAX_BYTES)
        .last()
        .unwrap_or(0);
    text[..end].to_string()
}

/// SQL: event `e` of a ticket `t` changes the facts pack (D-1181-1, 2): a
/// park, a failure, a merge hold set or lifted, or a merge.
const PACK_EVENT: &str = "(e.name IN ('parked', 'spend.stopped', 'ci.tests_failed', '{HOLD}')
     OR e.name LIKE '%.failed'
     OR e.name = 'merge.done')";

impl Store {
    /// The note with `id`.
    pub(crate) fn status_note(&self, id: i64) -> Result<StatusNote, StoreError> {
        self.conn
            .query_row(
                "SELECT id, repo, role, by, at FROM status_notes WHERE id = ?1",
                [id],
                |row| {
                    Ok(StatusNote {
                        id: row.get(0)?,
                        repo: row.get(1)?,
                        role: row.get(2)?,
                        by: row.get(3)?,
                        at: Timestamp(row.get(4)?),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::Activation(format!("no status note {id}")))
    }

    /// `repo`'s role when it can write a note, else why not: the repo names
    /// no role, or the role has activations off (D-1181-1, 4).
    fn status_role(&self, repo: &str) -> Result<String, String> {
        let Some(role) = self.routing.repo_roles.get(repo) else {
            return Err(format!(
                "{repo} has no role: its [repos.\"{repo}\"] table names none"
            ));
        };
        if !self.routing.activating.contains_key(role) {
            return Err(format!(
                "{repo}'s role {role} has activations off: its [roles.{role}] table needs activations = true, a charter and a model"
            ));
        }
        Ok(role.clone())
    }

    /// When `repo`'s last note was started, if it had one.
    fn last_status_note(&self, repo: &str) -> Result<Option<Timestamp>, StoreError> {
        let at: Option<i64> = self.conn.query_row(
            "SELECT MAX(at) FROM status_notes WHERE repo = ?1",
            [repo],
            |row| row.get(0),
        )?;
        Ok(at.map(Timestamp))
    }

    /// When `repo`'s last note that ended `settled` was started, before note
    /// `before` when given. A note whose activation failed, was interrupted
    /// or is still live consumed no activity: the next one counts again what
    /// it was to report (t-1181 review).
    fn last_good_status_note(
        &self,
        repo: &str,
        before: Option<i64>,
    ) -> Result<Option<(Timestamp, Through)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT n.at, n.through_event, n.through_post, n.through_ticket
                 FROM status_notes n JOIN activations a
                   ON a.subject_kind = 'status' AND a.subject_id = CAST(n.id AS TEXT)
                 WHERE n.repo = ?1 AND n.id < ?2
                   AND a.state = 'ended' AND a.end_reason = 'settled'
                 ORDER BY n.id DESC LIMIT 1",
                params![repo, before.unwrap_or(i64::MAX)],
                |row| {
                    Ok((
                        Timestamp(row.get(0)?),
                        Through {
                            event: row.get(1)?,
                            post: row.get(2)?,
                            ticket: row.get(3)?,
                        },
                    ))
                },
            )
            .optional()?)
    }

    /// The newest event, post and ticket in the store now.
    fn through_now(&self) -> Result<Through, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT MAX(seq) FROM events), 0),
                    COALESCE((SELECT MAX(id) FROM posts), 0),
                    COALESCE((SELECT MAX(id) FROM tickets), 0)",
            [],
            |row| {
                Ok(Through {
                    event: row.get(0)?,
                    post: row.get(1)?,
                    ticket: row.get(2)?,
                })
            },
        )?)
    }

    /// The `status` activation of `repo` queued or running, if one is.
    fn live_status_note(&self, repo: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT a.id FROM activations a JOIN status_notes n
                   ON a.subject_kind = 'status' AND a.subject_id = CAST(n.id AS TEXT)
                 WHERE n.repo = ?1 AND a.state IN ('queued', 'running')
                 ORDER BY a.id LIMIT 1",
                [repo],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Write a note row for `repo` and queue its role's `status` activation
    /// on it, opening the repo's status channel first when no channel has
    /// its slug. Returns the activation's id and the note's. For the caller's
    /// transaction.
    fn queue_status_note(
        &self,
        repo: &str,
        role: &str,
        by: &str,
    ) -> Result<(i64, i64), StoreError> {
        let slug = status_slug(repo);
        if self.find_work(&slug)?.is_none() {
            // Another channel may have been given this name: number it.
            let mut name = status_line(&format!("{repo} status"));
            let mut n = 1;
            loop {
                match self.check_shown_name(&name, None) {
                    Ok(()) => break,
                    Err(StoreError::Taken(_)) => {
                        n += 1;
                        name = status_line(&format!("{n}: {repo} status"));
                    }
                    Err(error) => return Err(error),
                }
            }
            self.open_work(&NewWork {
                slug,
                name,
                scope: status_line(&format!("Status notes from {role}, {repo}'s role")),
                keeper: None,
                by: role.to_string(),
            })?;
        }
        let through = self.through_now()?;
        let note: i64 = self.conn.query_row(
            "INSERT INTO status_notes (repo, role, by, at, through_event, through_post, through_ticket)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
            params![
                repo,
                role,
                by,
                self.now().0,
                through.event,
                through.post,
                through.ticket
            ],
            |row| row.get(0),
        )?;
        let subject = Subject::of(SubjectKind::Status, Some(note));
        let activation = self.insert_activation(role, subject, None, false, by, None, None)?;
        Ok((activation, note))
    }

    /// Start `repo`'s status note now (`yard status --note <repo>`): refused,
    /// naming the reason, when the repo has no role, its role has
    /// activations off, or one of its notes or preparation runs is queued or
    /// running. A note on demand resets the schedule's clock (D-1181-1, 2).
    /// Returns the activation's id, the preparation run's when one goes
    /// first ([`Store::is_status_prep`]); it does not wait for the post.
    pub(crate) fn note_status(&self, repo: &str, by: &str) -> Result<i64, StoreError> {
        let role = self.status_role(repo).map_err(StoreError::Activation)?;
        let tx = self.transaction()?;
        if let Some(live) = self.live_status_note(repo)? {
            return Err(StoreError::Activation(format!(
                "{repo}'s status note is already queued or running: A-{live}"
            )));
        }
        if let Some(prep) = self.open_status_prep(repo)? {
            return Err(StoreError::Activation(format!(
                "{repo}'s status note is already on its way: it follows its preparation run, A-{prep}"
            )));
        }
        let id = self.queue_prep_or_note(repo, &role, by)?;
        tx.commit()?;
        Ok(id)
    }

    /// Queue a `status` activation, or the preparation run before it, for
    /// each repo whose note is due: its role can activate, none of its notes
    /// or preparation runs is queued or running, `every_hours`
    /// have passed since its last note, and something that changes its pack
    /// happened since its last settled note ([`Store::status_activity`]); a
    /// repo with no settled note counts all it has. Any other repo is skipped with no
    /// word (D-1181-1, 4); `every_hours` 0 queues none. Returns the ids
    /// queued.
    pub(crate) fn queue_due_status(&self, every_hours: u64) -> Result<Vec<i64>, StoreError> {
        if every_hours == 0 {
            return Ok(Vec::new());
        }
        let period = (every_hours as i64).saturating_mul(HOUR_MS);
        let now = self.now().0;
        let tx = self.transaction()?;
        let mut queued = Vec::new();
        let repos: Vec<String> = self.routing.repo_roles.keys().cloned().collect();
        for repo in repos {
            let Ok(role) = self.status_role(&repo) else {
                continue;
            };
            if matches!(self.last_status_note(&repo)?, Some(last) if now - last.0 < period) {
                continue;
            }
            // Activity counts from the last note that settled, or from the
            // start for a repo with none: what is outstanding is noted even
            // when yardd was down or the schedule off for longer than a
            // period.
            let since = self
                .last_good_status_note(&repo, None)?
                .map(|(_, through)| through)
                .unwrap_or_default();
            if self.live_status_note(&repo)?.is_some()
                || self.open_status_prep(&repo)?.is_some()
                || !self.status_activity(&repo, since)?
            {
                continue;
            }
            queued.push(self.queue_prep_or_note(&repo, &role, "yardd")?);
        }
        tx.commit()?;
        Ok(queued)
    }

    /// Whether `repo` had pipeline activity after the marks `since` (ids, so a
    /// note and activity of one millisecond are told apart): an event of one of
    /// its tickets that changes the pack ([`PACK_EVENT`]), a gate ticket
    /// made, or a question or alert to the owner about one of its tickets or
    /// from its role outside any ticket (D-1181-1, 2).
    pub(crate) fn status_activity(&self, repo: &str, since: Through) -> Result<bool, StoreError> {
        let role = self.routing.repo_roles.get(repo);
        let pack_event = PACK_EVENT.replace("{HOLD}", TICKET_MERGE_HOLD);
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM events e JOIN tickets t ON t.id = e.ticket_id
                                WHERE t.repo = ?1 AND e.seq > ?2 AND {pack_event})
                     OR EXISTS (SELECT 1 FROM tickets WHERE repo = ?1 AND body = ?3
                                AND internal = 1 AND github_issue IS NULL AND id > ?5)
                     OR EXISTS (SELECT 1 FROM posts p LEFT JOIN tickets t ON t.id = p.ticket
                                WHERE p.addressee = '{OWNER}' AND p.kind IN ('question', 'alert')
                                  AND p.id > ?6
                                  AND (t.repo = ?1 OR (p.ticket IS NULL AND p.sender IS ?4)))"
            ),
            params![repo, since.event, GATE_BODY, role, since.ticket, since.post],
            |row| row.get(0),
        )?)
    }

    /// The facts pack of `note`: everything its role needs to write the
    /// note, so the activation reads nothing else (D-1181-1). An empty list
    /// says "None."; a pack past [`crate::values::constants::PACK_MAX_BYTES`]
    /// leaves lines out and counts them.
    pub(crate) fn status_facts(&self, note: &StatusNote) -> Result<String, StoreError> {
        let repo = note.repo.as_str();
        let now = self.now();
        let last = self.last_good_status_note(repo, Some(note.id))?;
        let since = last.map(|(at, _)| at);
        let counted = Since {
            marks: last.map(|(_, marks)| marks).unwrap_or_default(),
            at: since.unwrap_or(Timestamp(now.0 - FIRST_LOOKBACK_MS)),
            settled: last.is_some(),
        };
        let mut head = format!("Repo {repo}, as of {}.\n\n", when(now));
        head.push_str(&match since {
            Some(at) => format!("The last settled note was started {}.\n\n", when(at)),
            None => "This is the repo's first note.\n\n".to_string(),
        });
        let mut parks = Vec::new();
        for park in self.parks()? {
            if self.in_repo(park.ticket, repo)? {
                parks.push(park);
            }
        }

        let mut owed = Vec::new();
        for park in parks.iter().filter(|park| park.taker == OWNER) {
            owed.push(format!(
                "- {} {}: parked `{}` for the owner since {}. {}. {}",
                park.ticket,
                self.ticket_title(park.ticket)?,
                park.reason,
                when(park.since),
                park_headline(&park.reason),
                one_line(&park.cause, LINE_MAX)
            ));
        }
        for (post, ticket) in self.owed_to_owner()? {
            let ours = match ticket {
                Some(ticket) => self.in_repo(ticket, repo)?,
                None => Some(&post.sender) == self.routing.repo_roles.get(repo),
            };
            if ours {
                let about = ticket.map(|t| format!(" on {t}")).unwrap_or_default();
                owed.push(format!(
                    "- P-{} {} from {}{about}, open since {}: {}",
                    post.id,
                    post.kind.word(),
                    post.sender,
                    when(post.at),
                    post_text(&post)
                ));
            }
        }
        let owed = owed
            .into_iter()
            .map(|text| Line::new(Kind::Owed, text))
            .collect();
        let mut sections = vec![Section::new(
            "Owed to the owner (cards and parks)",
            Why::None,
            owed,
        )];

        let mut holds = Vec::new();
        for (ticket, hold) in self.merge_holds()? {
            if self.in_repo(ticket, repo)? {
                holds.push(format!(
                    "- {ticket} {}: held by {} since {}: {}",
                    self.ticket_title(ticket)?,
                    hold.by,
                    when(hold.since),
                    one_line(&hold.why, LINE_MAX)
                ));
            }
        }
        sections.push(Section::plain("Merge holds", holds));

        let mut parked = Vec::new();
        for park in parks.iter().filter(|park| park.taker != OWNER) {
            let marks = self.park_marks(park.ticket, &park.reason, false, &note.role)?;
            parked.push(format!(
                "- {} {}: `{}`, taken by {}, since {}. {}{marks}",
                park.ticket,
                self.ticket_title(park.ticket)?,
                park.reason,
                park.taker,
                when(park.since),
                park_says(park),
            ));
        }
        sections.push(Section::plain("Parked (taken by a role)", parked));
        sections.push(Section::plain(
            "Open milestone gates",
            self.open_gates(repo)?,
        ));
        sections.push(self.repeats_section(repo, &note.role, Timestamp(now.0 - WEEK_MS))?);
        let cost = self.cost_section(repo, note.at, since)?;
        sections.push(Section::plain(
            "Cost",
            cost.lines().map(str::to_string).collect(),
        ));
        sections.push(Section::plain(
            "Progress",
            self.progress_section(repo, note.at)?,
        ));
        sections.push(self.merged_section(repo, counted)?);
        sections.push(self.running_section(repo)?);
        sections.push(self.role_section(repo, &note.role, counted)?);
        sections.push(Section::plain("Milestones", self.milestone_counts(repo)?));
        // The part the pack is held in adds a heading and a blank line.
        let around = crate::values::text::heading("The facts pack").len() + 2;
        Ok(fit(
            &head,
            sections,
            crate::values::constants::PACK_MAX_BYTES - around,
        ))
    }

    /// What the note of `role` must know of a role's park of `ticket` with
    /// `reason`: that the owner stopped it, and the first line of an owner's
    /// decision recorded after it began. The park is the newest, or with
    /// `of_reason` the newest with that reason. A record for its recorder
    /// alone keeps its words from another role (D-1452-1).
    fn park_marks(
        &self,
        ticket: TicketId,
        reason: &str,
        of_reason: bool,
        role: &str,
    ) -> Result<String, StoreError> {
        let parked: Option<(i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT seq, json_extract(payload, '$.stopped_by') FROM events
                 WHERE ticket_id = ?1 AND name IN ('parked', 'spend.stopped')
                   AND (?2 IS NULL OR json_extract(payload, '$.reason') = ?2)
                 ORDER BY seq DESC LIMIT 1",
                params![ticket.0, of_reason.then_some(reason)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((seq, stopped_by)) = parked else {
            return Ok(String::new());
        };
        let mut marks = String::new();
        if reason == "stopped" && matches!(stopped_by.as_deref(), Some(OWNER | "admin")) {
            marks.push_str(" [stopped by the owner]");
        }
        let decided: Vec<i64> = self
            .conn
            .prepare(
                "SELECT n FROM decisions
                 WHERE ticket_id = ?1 AND kind IN ('owner', 'owner_session')
                   AND retracted_at IS NULL AND after_seq >= ?2
                 ORDER BY id DESC",
            )?
            .query_map(params![ticket.0, seq], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for n in decided {
            let decision = self.decision_named(&format!("D-{}-{n}", ticket.0))?;
            if !self.owner_answer_holds(&decision)? {
                continue;
            }
            let recorder = decision.recorded_by.as_deref().unwrap_or_default();
            let said = if self.recorder_only(&decision)? && recorder != role {
                format!("{}, for {recorder} only", decision.name())
            } else {
                let first = decision.text.trim().lines().next().unwrap_or_default();
                one_line(first, LINE_MAX)
            };
            marks.push_str(&format!(" [owner's decision since: {said}]"));
            break;
        }
        Ok(marks)
    }

    /// What waits on the owner in an open thread (console-api.md, Needs
    /// you): each oldest unanswered question or unresolved alert, with the
    /// ticket its thread is about.
    fn owed_to_owner(&self) -> Result<Vec<(Post, Option<TicketId>)>, StoreError> {
        Ok(self
            .open_topics(OWNER)?
            .iter()
            .filter_map(|topic| {
                let post = topic.needs(OWNER)?;
                Some((post.clone(), post.ticket.or(topic.root.ticket)))
            })
            .collect())
    }

    /// Whether `ticket` is one of `repo`'s.
    fn in_repo(&self, ticket: TicketId, repo: &str) -> Result<bool, StoreError> {
        Ok(self.ticket_repo(ticket)?.as_deref() == Some(repo))
    }

    fn ticket_title(&self, ticket: TicketId) -> Result<String, StoreError> {
        Ok(self.conn.query_row(
            "SELECT title FROM tickets WHERE id = ?1",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Each open gate ticket of `repo` an import made, with the open
    /// tickets behind it.
    fn open_gates(&self, repo: &str) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT g.id, g.title,
                    (SELECT COUNT(*) FROM deps d JOIN tickets b ON b.id = d.ticket_id
                     WHERE d.blocked_by = g.id AND b.state = 'open')
             FROM tickets g
             WHERE g.repo = ?1 AND g.body = ?2 AND g.internal = 1
               AND g.github_issue IS NULL AND g.state = 'open'
             ORDER BY g.id",
        )?;
        let rows = statement
            .query_map(params![repo, GATE_BODY], |row| {
                let (id, title, behind): (i64, String, i64) =
                    (row.get(0)?, row.get(1)?, row.get(2)?);
                Ok(format!(
                    "- {} {title}: {behind} open tickets behind it",
                    TicketId(id)
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// One line of counts per milestone of `repo` with an open ticket, in
    /// rank order, then the open tickets with no milestone.
    fn milestone_counts(&self, repo: &str) -> Result<Vec<String>, StoreError> {
        let mut lines: Vec<String> = self
            .milestone_list(Some(repo))?
            .into_iter()
            .filter(|row| row.open > 0)
            .map(|row| format!("- {}: {} open, {} done", row.name, row.open, row.done))
            .collect();
        let loose: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM tickets WHERE repo = ?1 AND state = 'open' AND milestone IS NULL",
            [repo],
            |row| row.get(0),
        )?;
        if loose > 0 {
            lines.push(format!("- (no milestone): {loose} open"));
        }
        Ok(lines)
    }
}

/// What a park is: its headline, then its cause. A park with no detail has
/// its headline for a cause, said once.
fn park_says(park: &Park) -> String {
    let headline = park_headline(&park.reason);
    let cause = park.cause.trim();
    if cause.trim_end_matches('.') == headline.trim_end_matches('.') {
        format!("{headline}.")
    } else {
        format!("{headline}. {}", one_line(cause, LINE_MAX))
    }
}

/// What a question or alert says, in one line: a question's title, context,
/// options and recommendation, or an alert's whole body, fitted to
/// [`BODY_MAX`] bytes. The pack's own cap bounds the whole.
fn post_text(post: &Post) -> String {
    let text = match (post.kind, QuestionBody::parse(&post.body)) {
        (PostKind::Question, Ok(q)) => {
            let options: Vec<String> = q
                .options
                .iter()
                .map(|o| {
                    format!(
                        "{}) {}{}",
                        o.key,
                        o.label,
                        if o.recommended { " (recommended)" } else { "" }
                    )
                })
                .collect();
            format!(
                "{} Context: {} Options: {} Recommendation: {}",
                q.title,
                q.context.join(" "),
                options.join("; "),
                q.recommendation
            )
        }
        _ => post.body.clone(),
    };
    one_line(&text, BODY_MAX)
}

/// `text` on one line, fitted to `max` bytes.
fn one_line(text: &str, max: usize) -> String {
    cut(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

#[cfg(test)]
mod pack_tests;
#[cfg(test)]
mod prep_tests;
#[cfg(test)]
mod tests;
