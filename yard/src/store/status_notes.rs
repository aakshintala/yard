//! A repo's status note (`docs/design/roles.md`, section 3, "The status
//! note"; t-1181, D-1181-1): the `status_notes` table, when a repo's note is
//! due, a note started on demand, and the facts pack its `status`
//! activation reads in place of any tool call.
//!
//! Holds: `status_notes` rows, the activity that makes a note due, the
//! refusals of `yard status --note`, the status channel's slug, the pack.
//!
//! Edit it for: what a facts pack holds, what counts as activity, the
//! schedule. The template the role writes to is `briefs/status.md`.

use rusqlite::{OptionalExtension, params};

use super::import::GATE_BODY;
use super::merge_holds::TICKET_MERGE_HOLD;
use super::parks::park_headline;
use super::posts::{OWNER, Post, PostKind, QuestionBody};
use super::works::NewWork;
use super::{Store, StoreError, Subject, SubjectKind};
use crate::brief::{cut, when};
use crate::types::{TicketId, Timestamp};

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Repeats and the cost average look back this far.
const WEEK_MS: i64 = 7 * DAY_MS;
/// Bytes of a question's or alert's body in the pack.
const BODY_MAX: usize = 800;
/// A first note counts visible merges this far back.
const FIRST_LOOKBACK_MS: i64 = WEEK_MS;
/// Bytes of a park's cause, a hold's reason or a headline in the pack.
const LINE_MAX: usize = 200;
/// The times a ticket must stop or fail one way to be a repeat.
const REPEATS: i64 = 2;

/// One note `yardd` started for a repo: on schedule (`by` is `yardd`) or by
/// `yard status --note` (`by` is who ran it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusNote {
    pub id: i64,
    pub repo: String,
    pub role: String,
    pub by: String,
    pub at: Timestamp,
}

/// The newest event, post and ticket a note had seen when it was queued: the
/// boundary between the activity it consumed and what came after. Ids order
/// two rows of one millisecond, which their timestamps cannot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Through {
    pub event: i64,
    pub post: i64,
    pub ticket: i64,
}

/// The slug of `repo`'s status channel: its name after the owner, then
/// `-status`, as `yard-status` is for `<owner>/yard` (D-1181-1, 1).
pub fn status_slug(repo: &str) -> String {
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
/// park, a failure, a merge hold set or lifted, or the merge of a
/// `visible` ticket. Other merges do not count.
const PACK_EVENT: &str = "(e.name IN ('parked', 'spend.stopped', 'ci.tests_failed', '{HOLD}')
     OR e.name LIKE '%.failed'
     OR (e.name = 'merge.done' AND t.visible = 1))";

impl Store {
    /// The note with `id`.
    pub fn status_note(&self, id: i64) -> Result<StatusNote, StoreError> {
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
    /// its slug. Returns the activation's id. For the caller's transaction.
    fn queue_status_note(&self, repo: &str, role: &str, by: &str) -> Result<i64, StoreError> {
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
        self.insert_activation(role, subject, None, false, by, None, None)
    }

    /// Start `repo`'s status note now (`yard status --note <repo>`): refused,
    /// naming the reason, when the repo has no role, its role has
    /// activations off, or one of its notes is queued or running. A note on
    /// demand resets the schedule's clock (D-1181-1, 2). Returns the
    /// activation's id; it does not wait for the post.
    pub fn note_status(&self, repo: &str, by: &str) -> Result<i64, StoreError> {
        let role = self.status_role(repo).map_err(StoreError::Activation)?;
        let tx = self.transaction()?;
        if let Some(live) = self.live_status_note(repo)? {
            return Err(StoreError::Activation(format!(
                "{repo}'s status note is already queued or running: A-{live}"
            )));
        }
        let id = self.queue_status_note(repo, &role, by)?;
        tx.commit()?;
        Ok(id)
    }

    /// Queue a `status` activation for each repo whose note is due: its role
    /// can activate, none of its notes is queued or running, `every_hours`
    /// have passed since its last note, and something that changes its pack
    /// happened since its last settled note ([`Store::status_activity`]); a
    /// repo with no settled note counts all it has. Any other repo is skipped with no
    /// word (D-1181-1, 4); `every_hours` 0 queues none. Returns the ids
    /// queued.
    pub fn queue_due_status(&self, every_hours: u64) -> Result<Vec<i64>, StoreError> {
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
            if self.live_status_note(&repo)?.is_some() || !self.status_activity(&repo, since)? {
                continue;
            }
            queued.push(self.queue_status_note(&repo, &role, "yardd")?);
        }
        tx.commit()?;
        Ok(queued)
    }

    /// Whether `repo` had pipeline activity after the marks `since` (ids, so a
    /// note and activity of one millisecond are told apart): an event of one of
    /// its tickets that changes the pack ([`PACK_EVENT`]), a gate ticket
    /// made, or a question or alert to the owner about one of its tickets or
    /// from its role outside any ticket (D-1181-1, 2).
    pub fn status_activity(&self, repo: &str, since: Through) -> Result<bool, StoreError> {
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
    /// note, so the activation reads nothing else (D-1181-1). Each list
    /// shows at most 10 entries and counts the rest; an empty one says
    /// "None.".
    pub fn status_facts(&self, note: &StatusNote) -> Result<String, StoreError> {
        let repo = note.repo.as_str();
        let now = self.now();
        let last = self.last_good_status_note(repo, Some(note.id))?;
        let since = last.map(|(at, _)| at);
        let mut out = format!("Repo {repo}, as of {}.\n\n", when(now));
        out.push_str(&match since {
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
                cut(park.cause.trim(), LINE_MAX)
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
        section(&mut out, "Owed to the owner (cards and parks)", owed);

        let mut holds = Vec::new();
        for (ticket, hold) in self.merge_holds()? {
            if self.in_repo(ticket, repo)? {
                holds.push(format!(
                    "- {ticket} {}: held by {} since {}: {}",
                    self.ticket_title(ticket)?,
                    hold.by,
                    when(hold.since),
                    cut(hold.why.trim(), LINE_MAX)
                ));
            }
        }
        section(&mut out, "Merge holds", holds);

        let mut parked = Vec::new();
        for park in parks.iter().filter(|park| park.taker != OWNER) {
            // A park with no detail has its headline for a cause: say it once.
            let headline = park_headline(&park.reason);
            let cause = park.cause.trim();
            let cause = if cause.trim_end_matches('.') == headline.trim_end_matches('.') {
                String::new()
            } else {
                format!(" {}", cut(cause, LINE_MAX))
            };
            parked.push(format!(
                "- {} {}: `{}`, taken by {}, since {}. {headline}.{cause}",
                park.ticket,
                self.ticket_title(park.ticket)?,
                park.reason,
                park.taker,
                when(park.since),
            ));
        }
        section(&mut out, "Parked (taken by a role)", parked);

        section(&mut out, "Open milestone gates", self.open_gates(repo)?);
        section(
            &mut out,
            "Stopped or failed the same way twice or more (7 days)",
            self.repeats(repo, Timestamp(now.0 - WEEK_MS))?,
        );
        out.push_str(&format!("### Cost\n\n{}\n\n", self.repo_cost(repo, now)?));
        section(
            &mut out,
            "Merged and visible since the last note (not yet seen by the owner)",
            self.merged_visible(repo, last.map(|(_, through)| through.event), now)?,
        );
        section(&mut out, "Milestones", self.milestone_counts(repo)?);
        Ok(out)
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

    /// Each open ticket of `repo` that since `since` parked with one reason,
    /// or wrote one `*.failed` event, two or more times.
    fn repeats(&self, repo: &str, since: Timestamp) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT e.ticket_id, t.title,
                    CASE WHEN e.name = 'parked'
                         THEN 'parked `' || COALESCE(json_extract(e.payload, '$.reason'), '') || '`'
                         ELSE e.name END AS way,
                    COUNT(*) AS n
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE t.repo = ?1 AND t.state = 'open' AND e.at >= ?2
               AND (e.name IN ('parked', 'ci.tests_failed', 'spend.stopped') OR e.name LIKE '%.failed')
             GROUP BY e.ticket_id, way HAVING COUNT(*) >= ?3
             ORDER BY n DESC, e.ticket_id",
        )?;
        let rows = statement
            .query_map(params![repo, since.0, REPEATS], |row| {
                let (id, title, way, n): (i64, String, String, i64) =
                    (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
                Ok(format!("- {} {title}: {way} {n} times", TicketId(id)))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The cost of `repo`'s jobs in the last 24 hours against the daily
    /// average of the 7 days before them.
    fn repo_cost(&self, repo: &str, now: Timestamp) -> Result<String, StoreError> {
        let (today, jobs, week): (f64, i64, f64) = self.conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN j.started_at >= ?2 THEN j.cost_usd END), 0.0),
                    COUNT(CASE WHEN j.started_at >= ?2 THEN 1 END),
                    COALESCE(SUM(CASE WHEN j.started_at < ?2 THEN j.cost_usd END), 0.0)
             FROM jobs j JOIN runs r ON r.id = j.run_id JOIN tickets t ON t.id = r.ticket_id
             WHERE t.repo = ?1 AND j.started_at >= ?3",
            params![repo, now.0 - DAY_MS, now.0 - DAY_MS - WEEK_MS],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(format!(
            "Last 24 hours: ${today:.2} over {jobs} jobs. Daily average of the 7 days before: ${:.2}.",
            week / 7.0
        ))
    }

    /// Each `visible` ticket of `repo` merged since `since`, with its
    /// summary. No deploy record exists for most repos, so a merge since
    /// the last note stands for merged and not yet deployed (roles.md,
    /// "The status note").
    fn merged_visible(
        &self,
        repo: &str,
        after_event: Option<i64>,
        now: Timestamp,
    ) -> Result<Vec<String>, StoreError> {
        // After a settled note, its event mark bounds; before one, a week.
        let floor = match after_event {
            Some(_) => i64::MIN,
            None => now.0 - FIRST_LOOKBACK_MS,
        };
        let mut statement = self.conn.prepare(
            "SELECT t.id, COALESCE(t.summary, t.title) FROM tickets t
             WHERE t.repo = ?1 AND t.visible = 1
               AND EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = t.id
                           AND e.name = 'merge.done' AND e.seq > ?2 AND e.at > ?3)
             ORDER BY t.id",
        )?;
        let rows = statement
            .query_map(params![repo, after_event.unwrap_or(0), floor], |row| {
                let (id, summary): (i64, String) = (row.get(0)?, row.get(1)?);
                Ok(format!("- {}: {summary}", TicketId(id)))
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
    cut(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        BODY_MAX,
    )
}

/// Append `### title` and its lines, or "None.".
fn section(out: &mut String, title: &str, lines: Vec<String>) {
    out.push_str(&format!("### {title}\n\n"));
    if lines.is_empty() {
        out.push_str("None.\n\n");
        return;
    }
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push('\n');
}

#[cfg(test)]
mod tests;
