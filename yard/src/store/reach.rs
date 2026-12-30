//! Decision reach (`docs/design/roles.md`, section 2b). A decision post
//! settles its ticket (`ticket`), or sets a rule every ticket in a repo must
//! follow (`repo`) until the change that writes it into the repo's document
//! merges. A `repo` decision's state is read from the store, never stored.
//!
//! Holds: A decision post's reach: the checks of `yard post --kind
//! decision --reach`, the document ticket filed in the post's transaction,
//! `repo` decision states.
//!
//! Edit it for: Decision reach (`docs/design/roles.md`, section 2b).

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::posts::{COLUMNS, Post, row_post};
use super::{NewPost, NewTicket, Store, StoreError, TicketKind, TicketState, parsed};
use crate::values::ids::{TicketId, Tier};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachKind {
    /// It settles only its ticket.
    Ticket,
    /// A rule other tickets in the repo must follow.
    Repo,
}

impl ReachKind {
    pub(crate) fn word(self) -> &'static str {
        match self {
            ReachKind::Ticket => "ticket",
            ReachKind::Repo => "repo",
        }
    }
}

/// A decision post's reach, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reach {
    pub(crate) reach: ReachKind,
    /// `owner/name`; a `repo` decision's only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<String>,
    /// The document's path from the repo root; a `repo` decision's only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) doc: Option<String>,
    /// The ticket whose PR writes the rule into `doc`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) doc_ticket: Option<TicketId>,
    /// The decision post this one supersedes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) replaces: Option<i64>,
    /// A major decision: it takes effect when the role it is addressed to
    /// ratifies it (section 2b). False on a minor one and on a decision
    /// from before the column, which stands from the moment it is recorded.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) major: bool,
}

/// What `yard post --kind decision` asks for, before the checks of section
/// 2b. `repos` are the configured repos.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewReach {
    pub reach: Option<ReachKind>,
    pub repo: Option<String>,
    pub doc: Option<String>,
    pub doc_ticket: Option<TicketId>,
    pub replaces: Option<i64>,
    /// `--major`: the writer says the decision is major. `yardd` makes a
    /// `repo` decision and a charter diff major itself.
    pub major: bool,
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoDecisionState {
    /// Its document ticket is open with no `merge.done`. Live.
    Pending,
    /// Its document ticket closed with no `merge.done`. Live: its rule is in
    /// no document yet.
    Lapsed,
    /// Its document ticket has `merge.done`: the document carries it.
    Recorded,
    /// A later decision that stands names it in `replaces`: a minor one,
    /// or a major one once ratified.
    Replaced,
    /// Not ratified yet by the role it is addressed to: a proposal, shown
    /// in part 7 as awaiting that role and in no lane's Amendments. Not
    /// live: it displaces nothing yet.
    Awaiting,
    /// Objected to before it was ratified: in no brief until a decision
    /// replaces it.
    Objected,
}

impl RepoDecisionState {
    pub(crate) fn live(self) -> bool {
        matches!(self, RepoDecisionState::Pending | RepoDecisionState::Lapsed)
    }

    /// Whether brief part 7 shows it: a live decision, or one awaiting its
    /// ratifier.
    pub(crate) fn shown(self) -> bool {
        self.live() || self == RepoDecisionState::Awaiting
    }

    /// Whether `--replaces` may name it: any but one recorded or replaced.
    fn replaceable(self) -> bool {
        self.shown() || self == RepoDecisionState::Objected
    }
}

/// A `repo` decision and its state now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoDecision {
    pub(crate) post: Post,
    pub(crate) state: RepoDecisionState,
}

/// Where `major` sits in [`COLUMNS`]: after the reach and card columns.
const MAJOR_COLUMN: usize = 21;

/// The reach columns from `start` on. A decision from before reach, with
/// `reach` NULL, reads as `ticket`; a post of another kind has none.
pub(super) fn row_reach(
    row: &Row<'_>,
    start: usize,
    decision: bool,
) -> rusqlite::Result<Option<Reach>> {
    if !decision {
        return Ok(None);
    }
    let reach = match row.get::<_, Option<String>>(start)?.as_deref() {
        Some("repo") => ReachKind::Repo,
        _ => ReachKind::Ticket,
    };
    Ok(Some(Reach {
        reach,
        repo: row.get(start + 1)?,
        doc: row.get(start + 2)?,
        doc_ticket: row.get::<_, Option<i64>>(start + 3)?.map(TicketId),
        replaces: row.get(start + 4)?,
        major: row.get::<_, Option<bool>>(MAJOR_COLUMN)?.unwrap_or(false),
    }))
}

/// The state of the `repo` decision `p`, as SQL over `posts p`.
fn state_sql() -> String {
    format!(
        "CASE
     WHEN {} THEN 'replaced'
     WHEN {} THEN 'objected'
     WHEN {} THEN 'awaiting'
     {STATE_REST}",
        super::major::replaced("p"),
        super::major::objected("p"),
        super::major::unratified("p"),
    )
}

/// The states of a standing `repo` decision, after `replaced`, `objected`
/// and `awaiting`.
const STATE_REST: &str = "WHEN EXISTS (SELECT 1 FROM events e WHERE e.ticket_id = p.doc_ticket AND e.name = 'merge.done')
         THEN 'recorded'
     WHEN (SELECT t.state FROM tickets t WHERE t.id = p.doc_ticket) = 'closed' THEN 'lapsed'
     ELSE 'pending' END";

fn refused(reason: impl Into<String>) -> StoreError {
    StoreError::ReachRefused(reason.into())
}

/// Whether `body` names `word`, a post id or a document path, and not a
/// longer one that holds it: `P-1` is not in `P-12`, nor `AGENTS.md` in
/// `yard/AGENTS.md`. A full stop may end the sentence after it.
fn names(body: &str, word: &str) -> bool {
    let joins = |c: char| c.is_alphanumeric() || "_-/".contains(c);
    body.match_indices(word).any(|(at, _)| {
        let before = body[..at].chars().next_back();
        let mut after = body[at + word.len()..].chars();
        !before.is_some_and(|c| joins(c) || c == '.')
            && match after.next() {
                Some('.') => !after.next().is_some_and(char::is_alphanumeric),
                next => !next.is_some_and(joins),
            }
    })
}

/// A document path: relative, with no `..`.
fn check_doc(doc: &str) -> Result<(), StoreError> {
    let path = std::path::Path::new(doc);
    let parent = path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir));
    if doc.trim().is_empty() || path.is_absolute() || parent {
        return Err(refused(format!(
            "--doc {doc:?} must be a path from the repo root, not absolute and with no `..`"
        )));
    }
    Ok(())
}

impl Store {
    /// The reach a decision post may take, by the rules of section 2b.
    pub(super) fn check_reach(
        &self,
        new: &NewPost,
        asked: Option<&NewReach>,
    ) -> Result<Reach, StoreError> {
        let default = NewReach::default();
        let asked = asked.unwrap_or(&default);
        match asked.reach.unwrap_or(ReachKind::Ticket) {
            ReachKind::Ticket => {
                if asked.repo.is_some() || asked.doc.is_some() || asked.doc_ticket.is_some() {
                    return Err(refused(
                        "--repo, --doc and --doc-ticket are for a decision with --reach repo",
                    ));
                }
                if let Some(id) = asked.replaces {
                    let old = self.decision_post(id)?;
                    let old_reach = old.decision.as_ref().map(|reach| reach.reach);
                    if old_reach != Some(ReachKind::Ticket)
                        || new.ticket.is_none()
                        || old.ticket != new.ticket
                    {
                        return Err(refused(format!(
                            "--replaces P-{id}: a ticket decision replaces a ticket decision \
                             on the same ticket"
                        )));
                    }
                    self.refuse_replaced(id)?;
                }
                Ok(Reach {
                    reach: ReachKind::Ticket,
                    repo: None,
                    doc: None,
                    doc_ticket: None,
                    replaces: asked.replaces,
                    major: asked.major,
                })
            }
            ReachKind::Repo => self.check_repo_reach(new, asked),
        }
    }

    fn check_repo_reach(&self, new: &NewPost, asked: &NewReach) -> Result<Reach, StoreError> {
        let doc = asked
            .doc
            .clone()
            .ok_or_else(|| refused("--reach repo needs --doc: the document the rule belongs in"))?;
        check_doc(&doc)?;
        let ticket_repo = match new.ticket {
            Some(ticket) => Some(self.ticket(ticket)?.repo),
            None => None,
        };
        let repo = match (asked.repo.clone(), ticket_repo) {
            (None, None) => {
                return Err(refused(
                    "a repo decision needs --repo or a --ticket in the repo",
                ));
            }
            (Some(given), Some(ticket)) if given != ticket => {
                return Err(refused(format!(
                    "--repo {given} is not the ticket's repo, {ticket}"
                )));
            }
            (Some(repo), _) | (None, Some(repo)) => repo,
        };
        if !asked.repos.contains(&repo) {
            return Err(refused(format!("repo {repo} is not configured")));
        }
        if let Some(id) = asked.doc_ticket {
            let ticket = self.ticket(id)?;
            if ticket.state == TicketState::Closed {
                return Err(refused(format!("--doc-ticket {id} is closed")));
            }
            if ticket.repo != repo {
                return Err(refused(format!(
                    "--doc-ticket {id} is in {}, not {repo}",
                    ticket.repo
                )));
            }
        }
        if let Some(id) = asked.replaces {
            // A decision awaiting its ratifier, or objected to, may be
            // replaced too: an objected one goes forward only so.
            let state: Option<RepoDecisionState> = self.conn.query_row(
                &format!("SELECT {} FROM posts p WHERE p.id = ?1 AND p.repo = ?2 AND p.kind = 'decision' AND p.reach = 'repo'", state_sql()),
                params![id, repo],
                |row| parsed(row, 0),
            ).optional()?;
            let live = state.is_some_and(RepoDecisionState::replaceable);
            if !live {
                return Err(refused(format!(
                    "--replaces P-{id}: not a live repo decision in {repo}"
                )));
            }
            self.refuse_replaced(id)?;
            // One role alone does not drop what two agreed, nor put an
            // objected rule in force (D-2112-1). The flag itself is asked:
            // a charter diff, major by itself, is not enough.
            let old_major = self.post(id)?.decision.is_some_and(|reach| reach.major);
            if old_major && !asked.major {
                return Err(refused(format!(
                    "--replaces P-{id}: P-{id} is a major decision, so replacing it takes a \
                     second role: add --major --to <role>"
                )));
            }
        }
        Ok(Reach {
            reach: ReachKind::Repo,
            repo: Some(repo),
            doc: Some(doc),
            doc_ticket: asked.doc_ticket,
            replaces: asked.replaces,
            major: asked.major,
        })
    }

    fn decision_post(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.post(id)?;
        match post.kind {
            super::PostKind::Decision => Ok(post),
            _ => Err(refused(format!(
                "--replaces P-{id}: post {id} is not a decision"
            ))),
        }
    }

    fn refuse_replaced(&self, id: i64) -> Result<(), StoreError> {
        // Only a replacement that stands counts: one awaiting its
        // ratifier, or objected to, leaves the old decision live.
        let by: Option<i64> = self
            .conn
            .query_row(
                &format!(
                    "SELECT n.id FROM posts n WHERE n.replaces = ?1 AND {} LIMIT 1",
                    super::major::stands("n")
                ),
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(by) = by {
            return Err(refused(format!(
                "--replaces P-{id}: P-{by} already replaced it"
            )));
        }
        // A replacement still awaiting its ratifier also holds the place: two
        // could otherwise both be ratified and both stand.
        let pending: Option<i64> = self
            .conn
            .query_row(
                &format!(
                    "SELECT m.id FROM posts m WHERE m.replaces = ?1 AND NOT {} AND NOT {} LIMIT 1",
                    super::major::stands("m"),
                    super::major::objected("m")
                ),
                [id],
                |row| row.get(0),
            )
            .optional()?;
        match pending {
            Some(by) => Err(refused(format!(
                "--replaces P-{id}: P-{by} already replaces it and awaits its ratifier"
            ))),
            None => Ok(()),
        }
    }

    /// For a `repo` decision with no document ticket: file one in its repo,
    /// inside the caller's transaction, and record it on the post.
    pub(super) fn file_doc_ticket(&self, post: Post) -> Result<Post, StoreError> {
        let Some(reach) = &post.decision else {
            return Ok(post);
        };
        let (ReachKind::Repo, Some(repo), Some(doc), None) =
            (reach.reach, &reach.repo, &reach.doc, reach.doc_ticket)
        else {
            return Ok(post);
        };
        let id = post.id;
        let ticket = self.insert_ticket(&NewTicket {
            github_issue: None,
            repo: repo.clone(),
            title: format!("Record decision P-{id} in {doc}"),
            body: format!(
                "{}\n\nDocument: `{doc}`\n\nDone when:\n- [ ] `{doc}` states the rule of P-{id}.\n",
                post.body
            ),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        }, super::YARDD)?;
        self.conn.execute(
            "UPDATE posts SET doc_ticket = ?2 WHERE id = ?1",
            params![id, ticket.id.0],
        )?;
        let mut post = post;
        if let Some(reach) = &mut post.decision {
            reach.doc_ticket = Some(ticket.id);
        }
        Ok(post)
    }

    /// Inside a split's transaction: move the document ticket of each live
    /// `repo` decision that names `parent` to the slice that carries its rule.
    /// `slices` are each slice's ticket and own body, in build order: the
    /// first body naming the decision's post id takes it, else the first
    /// naming its document, else the last slice.
    pub(super) fn hand_on_doc_ticket(
        &self,
        parent: TicketId,
        slices: &[(TicketId, &str)],
    ) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, doc FROM (SELECT p.id, p.doc, {} AS state FROM posts p
             WHERE p.kind = 'decision' AND p.reach = 'repo' AND p.doc_ticket = ?1)
             WHERE state IN ('pending', 'lapsed')",
            state_sql(),
        ))?;
        let live: Vec<(i64, Option<String>)> = statement
            .query_map([parent.0], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (post, doc) in live {
            let id = format!("P-{post}");
            let first = |word: &str| slices.iter().find(|(_, body)| names(body, word));
            let heir = first(&id)
                .or_else(|| doc.as_deref().and_then(first))
                .or(slices.last());
            if let Some((heir, _)) = heir {
                self.conn.execute(
                    "UPDATE posts SET doc_ticket = ?2 WHERE id = ?1",
                    params![post, heir.0],
                )?;
            }
        }
        Ok(())
    }

    /// Every `repo` decision, in `repo` and by `sender` when given, with its
    /// state, oldest first.
    #[cfg(test)]
    pub(crate) fn repo_decisions(
        &self,
        repo: Option<&str>,
        sender: Option<&str>,
    ) -> Result<Vec<RepoDecision>, StoreError> {
        self.repo_decisions_matching(repo, sender, None, None, false)
    }

    /// Scope decision payloads in SQL, before any post is decoded. `shown`
    /// excludes historical decisions from briefs; `ticket` and `after` keep
    /// a conductor pass or an activation read independent of other tickets.
    pub(super) fn repo_decisions_matching(
        &self,
        repo: Option<&str>,
        sender: Option<&str>,
        ticket: Option<TicketId>,
        after: Option<i64>,
        shown: bool,
    ) -> Result<Vec<RepoDecision>, StoreError> {
        let columns = COLUMNS
            .split(", ")
            .map(|column| format!("p.{column}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT * FROM (SELECT {columns}, {state} AS state FROM posts p
             WHERE p.kind = 'decision' AND p.reach = 'repo'
               AND (?1 IS NULL OR p.repo = ?1) AND (?2 IS NULL OR p.sender = ?2)
               AND {ticket_filter} AND {after_filter})
             WHERE NOT ?5 OR state IN ('pending', 'lapsed', 'awaiting')
             ORDER BY id",
            state = state_sql(),
            ticket_filter = if ticket.is_some() {
                "p.ticket = ?3"
            } else {
                "?3 IS NULL"
            },
            after_filter = if after.is_some() {
                "p.at > ?4"
            } else {
                "?4 IS NULL"
            },
        ))?;
        let rows = statement.query_map(
            params![repo, sender, ticket.map(|t| t.0), after, shown],
            |row| {
                Ok(RepoDecision {
                    post: row_post(row)?,
                    state: parsed(row, super::posts::COLUMN_COUNT)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The live `repo` decisions of `repo`, and those awaiting their
    /// ratifier, newest first: what brief part 7 shows.
    pub(crate) fn live_repo_decisions(&self, repo: &str) -> Result<Vec<RepoDecision>, StoreError> {
        let mut live: Vec<RepoDecision> = self
            .repo_decisions_matching(Some(repo), None, None, None, true)?
            .into_iter()
            .collect();
        live.reverse();
        Ok(live)
    }

    /// The live decisions by one role, without decoding its historical
    /// recorded or replaced decisions.
    pub(crate) fn live_role_repo_decisions(
        &self,
        role: &str,
    ) -> Result<Vec<RepoDecision>, StoreError> {
        Ok(self
            .repo_decisions_matching(None, Some(role), None, None, true)?
            .into_iter()
            .filter(|decision| decision.state.live())
            .collect())
    }

    /// The decision posts on `ticket` in force now, oldest first: what a
    /// lane's Amendments carry. A `ticket` decision that stands and was not
    /// replaced, and a live `repo` decision recorded on the ticket. A major
    /// decision is among them only once its ratifier ratified it, and the
    /// decision it replaces stays until then (roles.md section 2b).
    pub(crate) fn amending_decision_posts(
        &self,
        ticket: TicketId,
    ) -> Result<Vec<Post>, StoreError> {
        let mut posts = Vec::new();
        for post in self.ticket_decision_posts(ticket)? {
            if self.decision_standing(&post)? == super::DecisionStanding::Stands {
                posts.push(post);
            }
        }
        posts.extend(
            self.repo_decisions_matching(None, None, Some(ticket), None, true)?
                .into_iter()
                .filter(|decision| decision.state.live())
                .map(|decision| decision.post),
        );
        posts.sort_by_key(|post| post.id);
        Ok(posts)
    }

    /// The `ticket` decision posts on `ticket` that no later decision that
    /// stands replaced and no objection stopped before ratification, newest
    /// first. A major one awaiting its ratifier is among them: read
    /// [`Store::decision_standing`] to tell.
    pub(crate) fn ticket_decision_posts(&self, ticket: TicketId) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts p
             WHERE kind = 'decision' AND ticket = ?1 AND (reach IS NULL OR reach = 'ticket')
               AND NOT {} AND NOT {}
             ORDER BY id DESC",
            super::major::replaced("p"),
            super::major::objected("p"),
        ))?;
        let rows = statement.query_map([ticket.0], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::PostKind;
    use crate::store::testing::{store, ticket};

    pub(crate) const REPO: &str = "example/widgets";

    pub(crate) fn decision(ticket: Option<TicketId>, body: &str) -> NewPost {
        NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Decision,
            ticket,
            reply_to: None,
            body: body.to_string(),
        }
    }

    pub(crate) fn repo_reach(doc: &str) -> NewReach {
        NewReach {
            reach: Some(ReachKind::Repo),
            doc: Some(doc.to_string()),
            repos: vec![REPO.to_string(), "example/other".to_string()],
            ..NewReach::default()
        }
    }

    fn tickets(store: &Store) -> usize {
        store.list_tickets().unwrap().len()
    }

    fn state(store: &Store, id: i64) -> RepoDecisionState {
        let all = store.repo_decisions(None, None).unwrap();
        all.into_iter().find(|d| d.post.id == id).unwrap().state
    }

    #[test]
    fn a_repo_decision_with_no_doc_ticket_files_one_in_its_transaction() {
        let (store, _) = store();
        let subject = ticket(&store, "subject", &[]).id;
        let post = store
            .new_post_reaching(
                &decision(Some(subject), "No crate cycles."),
                Some(&repo_reach("docs/contracts.md")),
            )
            .unwrap();
        let reach = post.decision.clone().unwrap();
        assert_eq!(reach.reach, ReachKind::Repo);
        assert_eq!(reach.repo.as_deref(), Some(REPO));
        let filed = store.ticket(reach.doc_ticket.unwrap()).unwrap();
        assert_eq!(
            filed.title,
            format!("Record decision P-{} in docs/contracts.md", post.id)
        );
        assert!(filed.body.contains("No crate cycles."));
        assert!(filed.body.contains(&format!(
            "`docs/contracts.md` states the rule of P-{}",
            post.id
        )));
        assert_eq!(store.post(post.id).unwrap(), post);
        // A plain decision reads as reach ticket.
        let plain = store.new_post(&decision(Some(subject), "Ruling.")).unwrap();
        assert_eq!(plain.decision.unwrap().reach, ReachKind::Ticket);
    }

    #[test]
    fn a_refused_decision_files_no_ticket_and_writes_no_post() {
        let (store, _) = store();
        let subject = ticket(&store, "subject", &[]).id;
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        let other = store
            .new_ticket(&NewTicket {
                repo: "example/other".to_string(),
                ..crate::store::testing::new_ticket("other", &[])
            })
            .unwrap()
            .id;
        let before = (
            tickets(&store),
            store
                .posts_since(crate::values::ids::Timestamp(0))
                .unwrap()
                .len(),
        );
        let cases: Vec<(Option<TicketId>, NewReach)> = vec![
            (
                Some(subject),
                NewReach {
                    doc: None,
                    ..repo_reach("x")
                },
            ),
            (Some(subject), repo_reach("/etc/doc.md")),
            (Some(subject), repo_reach("docs/../secret.md")),
            (None, repo_reach("docs/a.md")),
            (
                Some(subject),
                NewReach {
                    repo: Some("example/other".into()),
                    ..repo_reach("docs/a.md")
                },
            ),
            (
                None,
                NewReach {
                    repo: Some("example/unknown".into()),
                    ..repo_reach("docs/a.md")
                },
            ),
            (
                Some(subject),
                NewReach {
                    doc_ticket: Some(closed),
                    ..repo_reach("docs/a.md")
                },
            ),
            (
                Some(subject),
                NewReach {
                    doc_ticket: Some(other),
                    ..repo_reach("docs/a.md")
                },
            ),
            (
                Some(subject),
                NewReach {
                    replaces: Some(999),
                    ..repo_reach("docs/a.md")
                },
            ),
            (
                Some(subject),
                NewReach {
                    doc: Some("docs/a.md".into()),
                    ..NewReach::default()
                },
            ),
        ];
        for (ticket, asked) in cases {
            let result = store.new_post_reaching(&decision(ticket, "Rule."), Some(&asked));
            assert!(result.is_err(), "{asked:?}");
        }
        let note = NewPost {
            kind: PostKind::Post,
            ..decision(None, "n")
        };
        assert!(matches!(
            store.new_post_reaching(&note, Some(&repo_reach("docs/a.md"))),
            Err(StoreError::ReachNotDecision)
        ));
        let after = (
            tickets(&store),
            store
                .posts_since(crate::values::ids::Timestamp(0))
                .unwrap()
                .len(),
        );
        assert_eq!(before, after);
    }

    #[test]
    fn the_document_ticket_of_a_repo_decision_wants_an_issue() {
        let (store, _) = store();
        let subject = ticket(&store, "subject", &[]);
        let post = store
            .new_post_reaching(
                &decision(Some(subject.id), "Rule."),
                Some(&repo_reach("docs/a.md")),
            )
            .unwrap();
        let doc = post.decision.unwrap().doc_ticket.unwrap();
        assert!(store.issues_wanted(&subject.repo).unwrap().contains(&doc));
    }

    #[test]
    fn a_repo_decision_is_pending_then_recorded_lapsed_or_replaced() {
        let (store, _) = store();
        let subject = ticket(&store, "subject", &[]).id;
        // Unmarked, so minor: each stands from its posting (roles.md
        // section 2b).
        let write = |doc_ticket: Option<TicketId>, replaces: Option<i64>| {
            let asked = NewReach {
                doc_ticket,
                replaces,
                ..repo_reach("docs/a.md")
            };
            store
                .new_post_reaching(&decision(Some(subject), "Rule."), Some(&asked))
                .unwrap()
        };
        let merged = write(None, None);
        let lapsed = write(None, None);
        let named = write(Some(subject), None);
        assert_eq!(named.decision.as_ref().unwrap().doc_ticket, Some(subject));
        assert_eq!(state(&store, merged.id), RepoDecisionState::Pending);
        let doc_ticket = |post: &Post| post.decision.as_ref().unwrap().doc_ticket.unwrap();
        store
            .append_event(doc_ticket(&merged), "merge.done", &json!({}))
            .unwrap();
        assert_eq!(state(&store, merged.id), RepoDecisionState::Recorded);
        store.close_ticket(doc_ticket(&lapsed)).unwrap();
        assert_eq!(state(&store, lapsed.id), RepoDecisionState::Lapsed);
        // A recorded decision cannot be replaced; a lapsed one can.
        let asked = NewReach {
            replaces: Some(merged.id),
            ..repo_reach("docs/a.md")
        };
        assert!(
            store
                .new_post_reaching(&decision(Some(subject), "R."), Some(&asked))
                .is_err()
        );
        let replacing = write(None, Some(lapsed.id));
        assert_eq!(state(&store, lapsed.id), RepoDecisionState::Replaced);
        let live: Vec<i64> = store
            .live_repo_decisions(REPO)
            .unwrap()
            .iter()
            .map(|d| d.post.id)
            .collect();
        assert_eq!(live, vec![replacing.id, named.id]);
    }

    #[test]
    fn a_ticket_decision_replaces_one_on_the_same_ticket_and_hides_it() {
        let (store, _) = store();
        let one = ticket(&store, "one", &[]).id;
        let two = ticket(&store, "two", &[]).id;
        let first = store
            .new_post(&decision(Some(one), "First reading."))
            .unwrap();
        let replace = |_ticket: TicketId, id| NewReach {
            replaces: Some(id),
            ..NewReach::default()
        };
        assert!(
            store
                .new_post_reaching(&decision(Some(two), "x"), Some(&replace(two, first.id)))
                .is_err()
        );
        let second = store
            .new_post_reaching(
                &decision(Some(one), "Corrected."),
                Some(&replace(one, first.id)),
            )
            .unwrap();
        assert!(
            store
                .new_post_reaching(&decision(Some(one), "y"), Some(&replace(one, first.id)))
                .is_err()
        );
        let ids: Vec<i64> = store
            .ticket_decision_posts(one)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, vec![second.id]);
    }
}
