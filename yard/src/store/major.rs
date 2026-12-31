//! Minor and major decisions (`docs/design/roles.md`, section 2b, ticket
//! R19). A minor decision stands from the moment one role records it, and
//! any role may object to it afterwards. A major decision is addressed to
//! the role that ratifies it and takes effect only when that role replies
//! `RATIFIED <id>`; until then the decision it replaces stays live. Every
//! decision written since R19 is a topic root, so its ratification and its
//! objections are replies in its topic.
//!
//! Holds: Minor and major decisions: `--major`, the default ratifier, the `Read
//! at` line, `RATIFIED` and `OBJECTION` replies and whether a decision stands;
//! the charter-change record and the unified-diff parser
//! (`major/charter_diff.rs`).
//!
//! Edit it for: Minor and major decisions (`docs/design/roles.md`, section 2b).

mod charter_changes;
pub(crate) mod charter_diff;
mod setting_approval;

use std::path::Path;

use rusqlite::params;

use super::posts::OWNER;
use super::{NewPost, NewReach, Post, PostKind, Store, StoreError};

/// SQL: decision `n` stands, so it can replace another: a minor decision, a
/// decision from before R19, or a major one its ratifier ratified.
pub(super) fn stands(n: &str) -> String {
    format!(
        "(COALESCE({n}.major, 0) = 0 OR EXISTS (SELECT 1 FROM posts v{n}
              WHERE v{n}.topic = {n}.id AND v{n}.verdict = 'ratified'))"
    )
}

/// SQL: decision `p` is replaced: a later decision that stands names it in
/// `replaces`.
pub(super) fn replaced(p: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM posts r{p} WHERE r{p}.replaces = {p}.id AND {})",
        stands(&format!("r{p}"))
    )
}

/// SQL: decision `p` is a major decision that has not been ratified.
pub(super) fn unratified(p: &str) -> String {
    format!("NOT {}", stands(p))
}

/// SQL: decision `p` is a major decision an objection stopped before it was
/// ratified: it is in no brief until a decision replaces it.
pub(super) fn objected(p: &str) -> String {
    format!(
        "({} AND EXISTS (SELECT 1 FROM posts o{p}
              WHERE o{p}.topic = {p}.id AND o{p}.verdict = 'objection'))",
        unratified(p)
    )
}

/// What a reply's first line makes of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecisionVerdict {
    /// `RATIFIED <id>`.
    Ratified,
    /// `OBJECTION <id>`.
    Objection,
}

impl DecisionVerdict {
    pub(crate) fn word(self) -> &'static str {
        match self {
            DecisionVerdict::Ratified => "RATIFIED",
            DecisionVerdict::Objection => "OBJECTION",
        }
    }

    fn stored(self) -> &'static str {
        match self {
            DecisionVerdict::Ratified => "ratified",
            DecisionVerdict::Objection => "objection",
        }
    }
}

/// The decision a verdict line names: by post id (`<n>` or `P-<n>`), or by
/// the name its text gives it, `DECISION-<word>-<n>` (t-1010).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DecisionRef {
    Post(i64),
    Name(String),
    TicketDecision(i64, i64),
}

impl DecisionRef {
    /// Whether `root` is the decision this names: its id, or a name its
    /// thread title or body carries as a whole token (D-1010-1). `title` is
    /// the thread's stored title, `""` when a rename never set one.
    pub(crate) fn names(&self, root: &Post, title: &str) -> bool {
        match self {
            DecisionRef::Post(id) => root.id == *id,
            DecisionRef::Name(name) => decision_names(title)
                .chain(decision_names(&root.body))
                .any(|carried| carried == name),
            DecisionRef::TicketDecision(..) => false,
        }
    }
}

impl std::fmt::Display for DecisionRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecisionRef::Post(id) => write!(f, "P-{id}"),
            DecisionRef::Name(name) => f.write_str(name),
            DecisionRef::TicketDecision(ticket, n) => write!(f, "D-{ticket}-{n}"),
        }
    }
}

/// Whether `id` is a decision name: `DECISION-<word>-<n>`, the word of
/// letters, digits and dashes (any of them, dashes included), and `<n>` a
/// positive number.
fn is_decision_name(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("DECISION-") else {
        return false;
    };
    let Some((word, n)) = rest.rsplit_once('-') else {
        return false;
    };
    !word.is_empty()
        && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && n.bytes().any(|b| b != b'0')
}

/// The decision names `text` carries as whole tokens: runs of letters,
/// digits and dashes that are decision names.
fn decision_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|token| is_decision_name(token))
}

/// The verdict a reply's first line gives and the decision it names, when
/// its first word is `RATIFIED` or `OBJECTION`; an error when the rest of
/// the line is not one decision id (`<n>`, `P-<n>` or
/// `DECISION-<word>-<n>`). `None` for any other reply.
pub(crate) fn verdict_line(body: &str) -> Option<Result<(DecisionVerdict, DecisionRef), String>> {
    let first = body
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end_matches('\r');
    let (verdict, rest) = match first.split_once(' ') {
        Some(("RATIFIED", rest)) => (DecisionVerdict::Ratified, rest),
        Some(("OBJECTION", rest)) => (DecisionVerdict::Objection, rest),
        _ if first == "RATIFIED" => (DecisionVerdict::Ratified, ""),
        _ if first == "OBJECTION" => (DecisionVerdict::Objection, ""),
        _ => return None,
    };
    let id = if let Some((ticket, n)) = rest.strip_prefix("D-").and_then(|s| s.split_once('-')) {
        ticket
            .parse::<i64>()
            .ok()
            .zip(n.parse::<i64>().ok())
            .filter(|(t, number)| {
                *t > 0 && *number > 0 && t.to_string() == ticket && number.to_string() == n
            })
            .map(|(ticket, n)| DecisionRef::TicketDecision(ticket, n))
    } else if is_decision_name(rest) {
        Some(DecisionRef::Name(rest.to_string()))
    } else {
        rest.strip_prefix("P-")
            .unwrap_or(rest)
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && !rest.starts_with('+'))
            .map(DecisionRef::Post)
    };
    Some(id.map(|id| (verdict, id)).ok_or_else(|| {
        format!(
            "a first line {} must be exactly `{} <decision id>`, such as `{} P-12` or \
             `{} DECISION-boxcap-1`; to say something else, start the reply with another line",
            verdict.word(),
            verdict.word(),
            verdict.word(),
            verdict.word()
        )
    }))
}

/// The lines below a ratification's first line: its conditions, trimmed;
/// empty for a bare `RATIFIED <id>`.
#[cfg(test)]
pub(crate) fn conditions(body: &str) -> &str {
    body.split_once('\n').map_or("", |(_, rest)| rest.trim())
}

/// Whether `body` carries the `Read at` line every decision from an
/// activation has: `Read at <12 hex>.` or `Read at: none.`, the line right
/// under its one-line opening paragraph. A decision written with the line
/// first is taken too.
pub(crate) fn reads_at(body: &str) -> bool {
    read_at_line(body).is_some()
}

/// The `Read at` line `reads_at` takes in `body`, as its index among the
/// lines and the line itself, `\r` trimmed: one of the first two lines.
pub(crate) fn read_at_line(body: &str) -> Option<(usize, &str)> {
    body.lines()
        .take(2)
        .map(|line| line.trim_end_matches('\r'))
        .enumerate()
        .find(|(_, line)| {
            *line == "Read at: none."
                || line
                    .strip_prefix("Read at ")
                    .and_then(|rest| rest.strip_suffix('.'))
                    .is_some_and(|sha| {
                        sha.len() == 12 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
        })
}

/// Whether a decision stands now (section 2b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DecisionStanding {
    /// In force: a minor decision, or a major one its ratifier ratified.
    Stands,
    /// A major decision its ratifier, named, has not ratified.
    Awaiting(String),
    /// A major decision objected to before it was ratified.
    Objected,
    /// A later decision that stands replaced it.
    Replaced,
}

fn refused(reason: impl Into<String>) -> StoreError {
    StoreError::ReachRefused(reason.into())
}

impl Store {
    /// Whether a verdict reference names this exact decision post.
    pub(crate) fn verdict_names(&self, id: &DecisionRef, root: &Post) -> Result<bool, StoreError> {
        if let DecisionRef::TicketDecision(ticket, n) = id {
            return Ok(self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM decisions WHERE ticket_id = ?1 AND n = ?2 AND post = ?3)",
                params![ticket, n, root.id], |row| row.get(0),
            )?);
        }
        Ok(id.names(root, &self.stored_title(root.id)?))
    }

    /// The newest decision that replaces post `id` and stands, as
    /// `yard read --decisions` counts it: none while no replacement stands.
    pub(crate) fn replaced_by(&self, id: i64) -> Result<Option<i64>, StoreError> {
        use rusqlite::OptionalExtension as _;
        let sql = format!(
            "SELECT r.id FROM posts r WHERE r.replaces = ?1 AND {} ORDER BY r.id DESC LIMIT 1",
            stands("r")
        );
        Ok(self
            .conn
            .query_row(&sql, [id], |row| row.get(0))
            .optional()?)
    }

    /// The role whose charter `body` is a diff of: a `---` and `+++` header
    /// pair naming the charter file `[roles.<name>] charter` names, and hunks.
    pub(crate) fn charter_of(&self, body: &str) -> Option<String> {
        let diffed = Path::new(charter_diff::target(body)?);
        self.routing
            .charters
            .iter()
            .find(|(_, charter)| charter.ends_with(diffed))
            .map(|(role, _)| role.clone())
    }

    /// The role whose charter `body` edits, when `body` is a diff that
    /// applies to that charter as the file now stands: the test the `improve`
    /// scope's charter exception makes, so a body that only looks like a diff
    /// is a general decision.
    pub(crate) fn charter_edit_of(&self, body: &str) -> Option<String> {
        let role = self.charter_of(body)?;
        let text = std::fs::read_to_string(self.routing.charters.get(&role)?).ok()?;
        charter_diff::patch(&text, body).ok()?;
        Some(role)
    }

    /// The ratifier section 2b gives a major decision by `author` with no
    /// `--to`, or `None` when it gives none: for a charter edit, a role that
    /// is neither its proposer nor the charter's own (the own-area default
    /// when the proposer is the charter's role); otherwise the own-area
    /// default.
    fn default_ratifier(&self, author: &str, charter: Option<&str>) -> Option<String> {
        let own_area = || {
            (self.routing.ratifiers.get(author))
                .filter(|role| self.is_role(role))
                .cloned()
        };
        match charter {
            Some(own) if own != author || own_area().is_none() => self
                .routing
                .roles
                .iter()
                .find(|role| *role != author && *role != own)
                .cloned(),
            _ => own_area(),
        }
    }

    /// The checks section 2b adds to a decision post, before its reach:
    /// the `Read at` line from an activation; whether it is major (`--major`
    /// or a charter diff); and a major decision's
    /// ratifier, the default when `--to` is left out. Returns the post with
    /// its addressee and whether it is major.
    pub(super) fn check_major(
        &self,
        new: &NewPost,
        asked: Option<&NewReach>,
    ) -> Result<(NewPost, bool), StoreError> {
        if self.activation_of(&new.sender).is_some() && !reads_at(&new.body) {
            return Err(refused(
                "the line right under a decision's opening paragraph, with no blank line between, is \
                 `Read at <12 hex characters of the commit>.`, or `Read at: none.` when you read no code",
            ));
        }
        let charter = self.charter_of(&new.body);
        let major = asked.is_some_and(|asked| asked.major) || charter.is_some();
        if !major {
            return Ok((new.clone(), false));
        }
        let author = new.sender.as_str();
        let ratifier = match &new.addressee {
            Some(to) => to.clone(),
            None => self
                .default_ratifier(author, charter.as_deref())
                .ok_or_else(|| {
                    refused(format!(
                        "a major decision needs --to, the role that ratifies it: no default \
                         ratifier exists for {author}"
                    ))
                })?,
        };
        if ratifier == author {
            return Err(refused(format!(
                "a major decision is ratified by another role, not by {author}, its author: \
                 address it with --to to the role whose area it touches"
            )));
        }
        // A charter edit to the owner is the proposal of a `## May decide`
        // edit that gives more power, which only the owner makes: no role
        // ratifies it, and `yard role charter apply` refuses it as
        // unratified. One that only narrows or rewords that section goes to
        // a role, and the chief installs it by hand once ratified.
        let to_owner = charter.is_some() && ratifier == OWNER;
        if !to_owner && !self.is_role(&ratifier) {
            return Err(refused(format!(
                "a major decision is addressed with --to to the role that ratifies it, and \
                 {ratifier} is not a configured role"
            )));
        }
        if let Some(own) = &charter
            && *own == ratifier
        {
            return Err(refused(format!(
                "a charter edit is never ratified by the charter's own role, {own}: \
                 address it to a role that is neither its proposer nor {own}"
            )));
        }
        let mut new = new.clone();
        new.addressee = Some(ratifier);
        Ok((new, true))
    }

    /// Where decision `post` stands now.
    pub(crate) fn decision_standing(&self, post: &Post) -> Result<DecisionStanding, StoreError> {
        let (replaced, ratified, objected): (bool, bool, bool) = self.conn.query_row(
            &format!(
                "SELECT {}, EXISTS (SELECT 1 FROM posts v WHERE v.topic = p.id
                                        AND v.verdict = 'ratified'),
                        EXISTS (SELECT 1 FROM posts v WHERE v.topic = p.id
                                        AND v.verdict = 'objection')
                 FROM posts p WHERE p.id = ?1",
                replaced("p")
            ),
            [post.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let major = post.decision.as_ref().is_some_and(|reach| reach.major);
        Ok(match (replaced, major, ratified, objected) {
            (true, ..) => DecisionStanding::Replaced,
            (_, false, ..) | (_, true, true, _) => DecisionStanding::Stands,
            (_, true, false, true) => DecisionStanding::Objected,
            (_, true, false, false) => DecisionStanding::Awaiting(post.addressee.clone()),
        })
    }

    /// When decision post `post` came into force: its posting time, and for a
    /// major decision the time of its ratification (none while it awaits one).
    pub(crate) fn decision_in_force_at(
        &self,
        post: &Post,
    ) -> Result<crate::values::ids::Timestamp, StoreError> {
        if !post.decision.as_ref().is_some_and(|reach| reach.major) {
            return Ok(post.at);
        }
        // A minor decision a ratification made major stood from its posting.
        let promoted: bool = self.conn.query_row(
            "SELECT promoted FROM posts WHERE id = ?1",
            [post.id],
            |row| row.get(0),
        )?;
        if promoted {
            return Ok(post.at);
        }
        let at: Option<i64> = self.conn.query_row(
            "SELECT MIN(at) FROM posts WHERE topic = ?1 AND verdict = 'ratified'",
            [post.id],
            |row| row.get(0),
        )?;
        Ok(at.map_or(post.at, crate::values::ids::Timestamp))
    }

    /// The addressee of a reply whose first line is a verdict on decision
    /// `id`, in the topic of `root`, or why it is refused (section 2b, and
    /// D-211-1 2). A ratification comes only from the role the decision is
    /// addressed to, of a major decision not yet ratified, objected or
    /// replaced, and goes to the author. An objection comes from any role
    /// but the author, to a decision not replaced; it goes to the author
    /// (P-1565), and the same role's second objection goes to the third role.
    pub(super) fn verdict_addressee(
        &self,
        new: &NewPost,
        root: &Post,
        (verdict, id): (DecisionVerdict, &DecisionRef),
    ) -> Result<String, StoreError> {
        let word = verdict.word();
        let refuse = |why: String| Err(StoreError::Board(format!("{word} {id} refused: {why}")));
        let title = self.stored_title(root.id)?;
        if root.kind != PostKind::Decision || !self.verdict_names(id, root)? {
            // A name the root does not carry: say which it does (D-1010-1).
            let carried = (root.kind == PostKind::Decision)
                .then(|| {
                    decision_names(&title)
                        .chain(decision_names(&root.body))
                        .next()
                })
                .flatten()
                .map_or(String::new(), |name| {
                    format!(" (this thread's decision is {name}, or P-{})", root.id)
                });
            return refuse(format!(
                "this thread is not about decision {id}{carried}; reply in the decision's own \
                 thread"
            ));
        }
        let sender = new.sender.as_str();
        if !self.is_role(sender) {
            return refuse(format!(
                "{sender} is not a configured role: only a role ratifies or objects, and a \
                 lane never does"
            ));
        }
        if sender == root.sender {
            return refuse(format!(
                "{sender} wrote it, and a role never ratifies or objects to its own decision"
            ));
        }
        let standing = self.decision_standing(root)?;
        if standing == DecisionStanding::Replaced {
            return refuse("a later decision replaced it".to_string());
        }
        let ratifier = root.addressee.as_str();
        match verdict {
            DecisionVerdict::Ratified => {
                let major = root.decision.as_ref().is_some_and(|reach| reach.major);
                if !major {
                    // Stored minor: a ratification only adds scrutiny, so
                    // any role but the decider may give it, and recording
                    // it flips the decision to major (D-1081-1).
                    return Ok(root.sender.clone());
                }
                if sender != ratifier {
                    return refuse(format!(
                        "only {ratifier}, the role it is addressed to, ratifies it"
                    ));
                }
                match standing {
                    DecisionStanding::Stands => refuse("it is ratified already".to_string()),
                    DecisionStanding::Objected => refuse(
                        "it was objected to; it goes forward only through a new decision \
                         with --replaces"
                            .to_string(),
                    ),
                    _ => Ok(root.sender.clone()),
                }
            }
            DecisionVerdict::Objection => {
                let again: bool = self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM posts WHERE topic = ?1 AND sender = ?2
                                      AND verdict = 'objection')",
                    params![root.id, sender],
                    |row| row.get(0),
                )?;
                if again {
                    // The third role decides: neither the author nor the
                    // objector, the ratifier first when it is neither.
                    let third = std::iter::once(ratifier)
                        .chain(self.routing.roles.iter().map(String::as_str))
                        .find(|role| *role != root.sender && *role != sender && self.is_role(role));
                    if let Some(third) = third {
                        return Ok(third.to_string());
                    }
                }
                // The author owes the reply, minor or ratified alike (P-1565).
                Ok(root.sender.clone())
            }
        }
    }

    /// Record `post`'s verdict and subscribe its writer to the decision's
    /// topic; the one the verdict is sent to is tagged, so subscribed too.
    pub(super) fn record_verdict(
        &self,
        post: &Post,
        verdict: DecisionVerdict,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE posts SET verdict = ?2 WHERE id = ?1",
            params![post.id, verdict.stored()],
        )?;
        let Some(root) = post.topic else {
            return Ok(());
        };
        if verdict == DecisionVerdict::Ratified {
            // A ratification of a decision stored minor makes it a major
            // one, ratified (D-1081-1).
            self.conn.execute(
                "UPDATE posts SET major = 1, promoted = 1 WHERE id = ?1
                   AND kind = 'decision' AND COALESCE(major, 0) = 0",
                [root],
            )?;
        }
        if post.sender != OWNER {
            self.subscribe(root, &post.sender)?;
        }
        Ok(())
    }

    /// Reopen the closed topic of decision `root` for a verdict by
    /// `sender`: a decision may be objected to at any time.
    pub(super) fn reopen_for_verdict(
        &self,
        root: &Post,
        sender: &str,
        verdict: DecisionVerdict,
    ) -> Result<(), StoreError> {
        let topic = self.topic(root.id)?;
        if topic.open {
            return Ok(());
        }
        let Some(close) = topic
            .replies
            .iter()
            .rev()
            .find(|post| post.kind == PostKind::Answer || super::resolves(post))
        else {
            return Ok(());
        };
        let mut name = sender.chars();
        let name: String = name
            .next()
            .map(|first| first.to_uppercase().chain(name).collect())
            .unwrap_or_default();
        let why = match verdict {
            DecisionVerdict::Ratified => "a ratification",
            DecisionVerdict::Objection => "an objection",
        };
        self.topic_event(
            root,
            Some(close.id),
            format!("{name} reopened this thread: {why}"),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod repo_rule_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::store::reach::tests::repo_reach;
    use crate::store::testing::{store, ticket};
    use crate::store::{ParkRouting, PostActivation, RepoDecisionState};
    use crate::values::ids::TicketId;

    /// A store whose roles have charters and start activations.
    pub(super) fn roles_store() -> Store {
        roles_store_with_clock().0
    }

    fn roles_store_with_clock() -> (Store, std::sync::Arc<crate::values::clock::fake::FakeClock>) {
        let (store, clock) = store();
        (routed(store), clock)
    }

    /// `store` with those roles.
    pub(super) fn routed(store: Store) -> Store {
        let charters: BTreeMap<String, PathBuf> = ["surveyor", "flywheel", "switchyard"]
            .iter()
            .map(|role| {
                (
                    role.to_string(),
                    PathBuf::from(format!("/etc/yard/{role}.md")),
                )
            })
            .collect();
        store.with_routing(ParkRouting {
            charters,
            starting: vec!["surveyor".into(), "flywheel".into(), "switchyard".into()],
            ..crate::store::testing::team()
        })
    }

    #[test]
    fn replacement_lookup_does_not_scan_unrelated_posts() {
        let (mut store, _) = store();
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x + 1 FROM n WHERE x < 2000)
             INSERT INTO posts (at, sender, addressee, kind, body)
             SELECT ?1, 'surveyor', 'flywheel', 'post', 'unrelated' FROM n",
                [store.now().0],
            )
            .unwrap();
        let work = crate::store::testing::count_work(&mut store);
        let before = work.taken().1;
        let sql = format!("SELECT {} FROM posts p WHERE p.id = ?1", replaced("p"));
        let replaced: bool = store.conn.query_row(&sql, [1], |row| row.get(0)).unwrap();
        assert!(!replaced);
        let steps = work.taken().1 - before;
        assert!(steps < 2, "replacement lookup took {steps}k steps");
        let plan = crate::store::testing::query_plan(&store, &sql);
        assert!(
            plan.iter().any(|line| line.contains("posts_replaces")),
            "{plan:?}"
        );
    }

    /// t-1010: a verdict line names a decision by `DECISION-<word>-<n>` as
    /// well as by `P-<n>`; an empty or space-containing id is still refused.
    #[test]
    fn verdict_line_takes_a_decision_name_id() {
        for word in ["RATIFIED", "OBJECTION"] {
            for id in [
                "P-12",
                "DECISION-boxcap-1",
                "DECISION-mig-name-2",
                "DECISION-topic--1",
                "DECISION--boxcap-1",
                "DECISION-boxcap--1",
            ] {
                let line = format!("{word} {id}");
                assert!(
                    matches!(verdict_line(&line), Some(Ok(_))),
                    "{line} is refused: {:?}",
                    verdict_line(&line)
                );
            }
            for id in [
                "",
                "DECISION-a b-1",
                "DECISION-boxcap-",
                "DECISION--1",
                "DECISION-1",
            ] {
                let line = format!("{word} {id}");
                assert!(matches!(verdict_line(&line), Some(Err(_))), "{line} taken");
            }
        }
    }

    pub(super) fn decision(
        sender: &str,
        to: Option<&str>,
        ticket: Option<TicketId>,
        body: &str,
    ) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: to.map(String::from),
            kind: PostKind::Decision,
            ticket,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn major() -> NewReach {
        NewReach {
            major: true,
            ..NewReach::default()
        }
    }

    fn decide(
        store: &Store,
        sender: &str,
        to: Option<&str>,
        asked: Option<NewReach>,
    ) -> Result<Post, StoreError> {
        let id = ticket(store, "subject", &[]).id;
        headed(
            store,
            &decision(sender, to, Some(id), "Rule."),
            asked.as_ref(),
        )
    }

    pub(super) fn reply(
        store: &Store,
        sender: &str,
        decision: i64,
        body: &str,
    ) -> Result<Post, StoreError> {
        post(
            store,
            &NewPost {
                sender: sender.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(decision),
                body: body.to_string(),
            },
        )
    }

    pub(super) fn charter_diff(file: &str) -> String {
        format!(
            "Read at: none.\n--- a/{file}\n+++ b/{file}\n@@ -1,1 +1,2 @@\n ## Standing rules\n+- Never retry a red CI twice.\n"
        )
    }

    pub(super) fn headed(
        store: &Store,
        new: &NewPost,
        asked: Option<&NewReach>,
    ) -> Result<Post, StoreError> {
        store.new_post_with(new, &[], (None, None), asked)
    }

    fn post(store: &Store, new: &NewPost) -> Result<Post, StoreError> {
        headed(store, new, None)
    }

    pub(super) fn refusal(result: Result<Post, StoreError>) -> String {
        result.unwrap_err().to_string()
    }

    /// Whether a post in the thread waits on `name`'s reply.
    fn waits(store: &Store, root: i64, name: &str) -> bool {
        store.topic(root).unwrap().waiting_on(name).is_some()
    }

    #[test]
    fn ratified_ticket_post_authorizes_override_by_post_or_decision_id() {
        use crate::store::overrides::OverrideRequest;
        use serde_json::json;

        for by_d in [false, true] {
            let store = roles_store();
            let ticket_id = ticket(&store, "parked", &[]).id;
            let command = "git push origin HEAD:yard/t-1";
            store
                .append_event(
                    ticket_id,
                    "parked",
                    &json!({
                        "step": "build", "reason": "denied",
                        "seen": format!("command: {command}\nrefused: denied")
                    }),
                )
                .unwrap();
            let root = headed(
                &store,
                &decision(
                    "surveyor",
                    Some("flywheel"),
                    Some(ticket_id),
                    &format!("The guard is wrong: {command}\nRead at: none."),
                ),
                Some(&major()),
            )
            .unwrap();
            let name = store.mint_post_decision(&root).unwrap().name();
            let roles = ["surveyor", "flywheel", "switchyard"];
            let request = OverrideRequest {
                by: "flywheel",
                decision: &name,
                ran: false,
                ran_as: None,
                read_park: None,
                roles: &roles,
            };
            let attempt = || store.unpark_override(ticket_id, &request, &Ok(vec![]), || Ok(()));
            assert!(
                attempt().is_err(),
                "an unratified decision must not release the park"
            );
            assert!(reply(&store, "flywheel", root.id, "RATIFIED D-999-1").is_err());
            let verdict = if by_d {
                name.clone()
            } else {
                format!("P-{}", root.id)
            };
            reply(&store, "flywheel", root.id, &format!("RATIFIED {verdict}")).unwrap();
            let event = attempt().unwrap();
            assert_eq!(event.payload["override"]["ratified_by"], "flywheel");
        }
    }

    #[test]
    fn override_rejects_posts_that_are_not_live_major_authorizations() {
        use crate::store::overrides::OverrideRequest;
        use serde_json::json;

        for case in [
            "minor",
            "promoted",
            "objected",
            "objected after",
            "replaced",
            "wrong command",
        ] {
            let store = roles_store();
            let id = ticket(&store, "parked", &[]).id;
            let command = "git push origin HEAD:yard/t-1";
            store
                .append_event(
                    id,
                    "parked",
                    &json!({"step":"build", "reason":"denied",
                "seen": format!("command: {command}")}),
                )
                .unwrap();
            let text = if case == "wrong command" {
                "another command"
            } else {
                command
            };
            let is_major = !matches!(case, "minor" | "promoted");
            let asked = NewReach {
                major: is_major,
                ..NewReach::default()
            };
            let root = headed(
                &store,
                &decision(
                    "surveyor",
                    Some("flywheel"),
                    Some(id),
                    &format!("Guard ruling: {text}\nRead at: none."),
                ),
                Some(&asked),
            )
            .unwrap();
            let name = store.mint_post_decision(&root).unwrap().name();
            if case == "objected" {
                reply(
                    &store,
                    "switchyard",
                    root.id,
                    &format!("OBJECTION P-{}\nNo.", root.id),
                )
                .unwrap();
            } else if case != "minor" {
                reply(
                    &store,
                    "flywheel",
                    root.id,
                    &format!("RATIFIED P-{}", root.id),
                )
                .unwrap();
            }
            if case == "objected after" {
                reply(
                    &store,
                    "switchyard",
                    root.id,
                    &format!("OBJECTION P-{}\nNo.", root.id),
                )
                .unwrap();
            }
            if case == "replaced" {
                let replacement = NewReach {
                    major: true,
                    replaces: Some(root.id),
                    ..NewReach::default()
                };
                let new = headed(
                    &store,
                    &decision(
                        "surveyor",
                        Some("flywheel"),
                        Some(id),
                        "A new ruling.\nRead at: none.",
                    ),
                    Some(&replacement),
                )
                .unwrap();
                reply(
                    &store,
                    "flywheel",
                    new.id,
                    &format!("RATIFIED P-{}", new.id),
                )
                .unwrap();
            }
            let roles = ["surveyor", "flywheel", "switchyard"];
            let request = OverrideRequest {
                by: "flywheel",
                decision: &name,
                ran: false,
                ran_as: None,
                read_park: None,
                roles: &roles,
            };
            assert!(
                store
                    .unpark_override(id, &request, &Ok(vec![]), || Ok(()))
                    .is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn major_is_set_by_the_flag_and_by_a_charter_diff_and_not_by_a_repo_reach() {
        let store = roles_store();
        let minor = decide(&store, "surveyor", Some("flywheel"), None).unwrap();
        assert!(!minor.decision.unwrap().major);
        let flagged = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        assert!(flagged.decision.unwrap().major);
        let repo = decide(
            &store,
            "surveyor",
            Some("flywheel"),
            Some(repo_reach("docs/a.md")),
        )
        .unwrap();
        assert!(!repo.decision.unwrap().major);
        let diff = post(
            &store,
            &decision(
                "surveyor",
                Some("switchyard"),
                None,
                &charter_diff("flywheel.md"),
            ),
        )
        .unwrap();
        assert!(diff.decision.unwrap().major);
        // Stored as major: read back the same.
        assert!(store.post(diff.id).unwrap().decision.unwrap().major);
    }

    #[test]
    fn a_major_decision_with_no_default_ratifier_and_no_to_is_refused() {
        let store = roles_store();
        let error = refusal(decide(&store, "coordinator", None, Some(major())));
        assert!(error.contains("--to"), "{error}");
        assert!(
            error.contains("no default ratifier exists for coordinator"),
            "{error}"
        );
        let error = refusal(decide(&store, OWNER, None, Some(major())));
        assert!(
            error.contains("no default ratifier exists for owner"),
            "{error}"
        );
    }

    #[test]
    fn a_major_decision_addressed_to_its_own_author_is_refused() {
        let store = roles_store();
        let error = refusal(decide(&store, "surveyor", Some("surveyor"), Some(major())));
        assert!(error.contains("not by surveyor, its author"), "{error}");
    }

    #[test]
    fn a_major_decision_addressed_to_all_or_to_no_role_is_refused() {
        let store = roles_store();
        for to in ["all", "t-9"] {
            let error = refusal(decide(&store, "surveyor", Some(to), Some(major())));
            assert!(error.contains("not a configured role"), "{to}: {error}");
        }
    }

    #[test]
    fn a_charter_edit_addressed_to_its_proposer_is_refused() {
        let store = roles_store();
        let new = decision(
            "surveyor",
            Some("surveyor"),
            None,
            &charter_diff("flywheel.md"),
        );
        let error = refusal(post(&store, &new));
        assert!(error.contains("its author"), "{error}");
    }

    #[test]
    fn a_charter_edit_addressed_to_the_charters_own_role_is_refused() {
        let store = roles_store();
        let new = decision(
            "surveyor",
            Some("flywheel"),
            None,
            &charter_diff("flywheel.md"),
        );
        let error = refusal(post(&store, &new));
        assert!(error.contains("charter's own role, flywheel"), "{error}");
    }

    #[test]
    fn the_default_ratifier_is_applied_when_to_is_left_out() {
        let store = roles_store();
        for (author, ratifier) in [
            ("surveyor", "flywheel"),
            ("flywheel", "surveyor"),
            ("switchyard", "surveyor"),
        ] {
            let post = decide(&store, author, None, Some(major())).unwrap();
            assert_eq!(post.addressee, ratifier, "{author}");
        }
        // A charter edit: the role that is neither the proposer nor the
        // charter's own; by the charter's own role, the own-area default.
        let other = post(
            &store,
            &decision("surveyor", None, None, &charter_diff("flywheel.md")),
        )
        .unwrap();
        assert_eq!(other.addressee, "switchyard");
        let own = post(
            &store,
            &decision("surveyor", None, None, &charter_diff("surveyor.md")),
        )
        .unwrap();
        assert_eq!(own.addressee, "flywheel");
        // A minor decision keeps needing --to.
        assert!(matches!(
            decide(&store, "surveyor", None, None),
            Err(StoreError::NoAddressee)
        ));
    }

    /// roles.md section 2b: `[roles.<name>] ratifier` names the own-area
    /// ratifier of roles named otherwise; a role with none needs `--to`.
    #[test]
    fn a_configured_ratifier_takes_a_major_decision_with_no_to() {
        let (store, _) = store();
        let store = store.with_routing(ParkRouting {
            roles: vec!["ops".into(), "design".into(), "pace".into()],
            ratifiers: [("ops", "design"), ("design", "pace")]
                .iter()
                .map(|(role, ratifier)| (role.to_string(), ratifier.to_string()))
                .collect(),
            ..crate::store::testing::team()
        });
        for (author, ratifier) in [("ops", "design"), ("design", "pace")] {
            let post = decide(&store, author, None, Some(major())).unwrap();
            assert_eq!(post.addressee, ratifier, "{author}");
        }
        let error = refusal(decide(&store, "pace", None, Some(major())));
        assert!(error.contains("--to"), "{error}");
    }

    #[test]
    fn a_role_with_no_own_area_default_gets_the_charter_default() {
        let (store, _) = store();
        let charters: BTreeMap<String, PathBuf> = ["coordinator", "surveyor", "flywheel"]
            .iter()
            .map(|role| {
                (
                    role.to_string(),
                    PathBuf::from(format!("/etc/yard/{role}.md")),
                )
            })
            .collect();
        let store = store.with_routing(ParkRouting {
            charters,
            roles: vec!["coordinator".into(), "surveyor".into(), "flywheel".into()],
            ..crate::store::testing::team()
        });
        let new = decision("coordinator", None, None, &charter_diff("coordinator.md"));
        let post = post(&store, &new).unwrap();
        assert_eq!(post.addressee, "surveyor");
    }

    #[test]
    fn a_major_decision_starts_its_ratifier_who_owes_until_it_ratifies() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        assert_eq!(
            store.post_activations(&post).unwrap(),
            [PostActivation::Starts("flywheel".to_string())]
        );
        assert!(waits(&store, post.id, "flywheel"));
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Awaiting("flywheel".to_string())
        );
        let ratified = reply(
            &store,
            "flywheel",
            post.id,
            &format!("RATIFIED {}", post.id),
        )
        .unwrap();
        assert_eq!(
            (ratified.addressee.as_str(), &ratified.tags[..]),
            ("all", &["surveyor".to_string()][..])
        );
        assert!(!waits(&store, post.id, "flywheel"));
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Stands
        );
        // A minor decision stands without a ratify.
        let minor = decide(&store, "surveyor", Some("flywheel"), None).unwrap();
        assert_eq!(
            store.decision_standing(&minor).unwrap(),
            DecisionStanding::Stands
        );
    }

    #[test]
    fn a_bare_ratified_is_accepted_and_lines_below_it_are_its_conditions() {
        let store = roles_store();
        let bare = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let ratified = reply(
            &store,
            "flywheel",
            bare.id,
            &format!("RATIFIED P-{}", bare.id),
        )
        .unwrap();
        assert_eq!(conditions(&ratified.body), "");
        let conditioned = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let body = format!("RATIFIED {}\nOnly for the widgets repo.\n", conditioned.id);
        let ratified = reply(&store, "flywheel", conditioned.id, &body).unwrap();
        assert_eq!(conditions(&ratified.body), "Only for the widgets repo.");
        let verdict: Option<String> = store
            .conn
            .query_row(
                "SELECT verdict FROM posts WHERE id = ?1",
                [ratified.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(verdict.as_deref(), Some("ratified"));
    }

    #[test]
    fn verdict_replies_are_read_by_their_first_line_however_long_what_follows_is() {
        let store = roles_store();
        let long = "x".repeat(300);
        let root = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let ratify = format!("RATIFIED P-{}\n{long}", root.id);
        let ratified = reply(&store, "flywheel", root.id, &ratify).unwrap();
        assert_eq!(conditions(&ratified.body), long);
        assert_eq!(
            store.decision_standing(&root).unwrap(),
            DecisionStanding::Stands
        );
        let root = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let object = format!("\nOBJECTION {}\n{long}", root.id);
        let objected = reply(&store, "switchyard", root.id, &object).unwrap();
        assert_eq!(objected.body, object.trim_start());
        assert_eq!(
            verdict_line(&objected.body),
            Some(Ok((DecisionVerdict::Objection, DecisionRef::Post(root.id))))
        );
        // The first line stays exact: words after the id are refused.
        let error = refusal(reply(
            &store,
            "flywheel",
            root.id,
            &format!("RATIFIED {} {long}", root.id),
        ));
        assert!(error.contains("must be exactly `RATIFIED"), "{error}");
    }

    /// D-1010-1: a `DECISION-<word>-<n>` verdict binds to the thread's root
    /// only when the root's text carries that name as a whole token; a
    /// mismatch is refused and names the decision the root carries.
    #[test]
    fn a_decision_name_verdict_binds_only_to_a_root_carrying_that_name() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let named = |body: &str| {
            headed(
                &store,
                &decision("surveyor", Some("flywheel"), Some(id), body),
                Some(&major()),
            )
            .unwrap()
        };
        let root = named("DECISION-boxcap-1: cap the box at four lanes.");
        // A longer name that starts with this one is not this one.
        let error = refusal(reply(
            &store,
            "flywheel",
            root.id,
            "RATIFIED DECISION-boxcap-12",
        ));
        assert!(
            error.contains("not about decision DECISION-boxcap-12"),
            "{error}"
        );
        assert!(
            error.contains("this thread's decision is DECISION-boxcap-1"),
            "{error}"
        );
        let error = refusal(reply(
            &store,
            "switchyard",
            root.id,
            "OBJECTION DECISION-other-1",
        ));
        assert!(error.contains("DECISION-boxcap-1"), "{error}");
        reply(
            &store,
            "switchyard",
            root.id,
            "OBJECTION DECISION-boxcap-1\nToo few.",
        )
        .unwrap();
        let root = named("Cap the box (`DECISION-box-cap-2`).");
        reply(&store, "flywheel", root.id, "RATIFIED DECISION-box-cap-2").unwrap();
        assert_eq!(
            store.decision_standing(&root).unwrap(),
            DecisionStanding::Stands
        );
        // A name with a dash at either end of its middle part is a name.
        let root = named("DECISION--box-cap--4 holds.");
        reply(&store, "flywheel", root.id, "RATIFIED DECISION--box-cap--4").unwrap();
        assert_eq!(
            store.decision_standing(&root).unwrap(),
            DecisionStanding::Stands
        );
        // A shorter name is not the longer one the root carries: whole
        // tokens only, for either verdict.
        let root = named("DECISION-boxcap-12: cap the box at four lanes.");
        for (sender, line) in [
            ("flywheel", "RATIFIED DECISION-boxcap-1"),
            ("switchyard", "OBJECTION DECISION-boxcap-1"),
        ] {
            let error = refusal(reply(&store, sender, root.id, line));
            assert!(
                error.contains("not about decision DECISION-boxcap-1 ")
                    || error.contains("not about decision DECISION-boxcap-1("),
                "{error}"
            );
            assert!(
                error.contains("this thread's decision is DECISION-boxcap-12"),
                "{error}"
            );
        }
        // A name the thread's title carries and its body does not binds.
        let root = named("Cap the box at four lanes.");
        store
            .rename_topic(root.id, "surveyor", "DECISION-boxcap-5 lane cap")
            .unwrap();
        let error = refusal(reply(
            &store,
            "flywheel",
            root.id,
            "RATIFIED DECISION-boxcap-50",
        ));
        assert!(
            error.contains("this thread's decision is DECISION-boxcap-5,"),
            "{error}"
        );
        reply(
            &store,
            "switchyard",
            root.id,
            "OBJECTION DECISION-boxcap-5\nToo few.",
        )
        .unwrap();
        let root = named("Cap the box at four lanes.");
        store
            .rename_topic(root.id, "surveyor", "DECISION-boxcap-6 lane cap")
            .unwrap();
        reply(&store, "flywheel", root.id, "RATIFIED DECISION-boxcap-6").unwrap();
        assert_eq!(
            store.decision_standing(&root).unwrap(),
            DecisionStanding::Stands
        );
        // A root that never names itself is still ratified by its post id.
        let root = named("Cap the box at four lanes.");
        let error = refusal(reply(
            &store,
            "flywheel",
            root.id,
            "RATIFIED DECISION-boxcap-3",
        ));
        assert!(!error.contains("this thread's decision is"), "{error}");
        reply(
            &store,
            "flywheel",
            root.id,
            &format!("RATIFIED P-{}", root.id),
        )
        .unwrap();
        assert_eq!(
            store.decision_standing(&root).unwrap(),
            DecisionStanding::Stands
        );
    }

    /// A ratification by name brings the decision into force for a running
    /// job of its ticket, as one by P-id does (D-1010-1).
    #[test]
    fn a_ratification_by_name_sends_the_decision_to_a_running_ticket_job() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store
            .new_job(run, id, crate::values::runner::JobKind::Build)
            .unwrap();
        store.set_job_handle(job.id, "job-1").unwrap();
        let root = headed(
            &store,
            &decision(
                "surveyor",
                Some("flywheel"),
                Some(id),
                "DECISION-boxcap-1: cap the box at four lanes.",
            ),
            Some(&major()),
        )
        .unwrap();
        // Posted but unratified: nothing is sent.
        assert!(store.sends_for(&job.key).unwrap().is_empty());
        reply(&store, "flywheel", root.id, "RATIFIED DECISION-boxcap-1").unwrap();
        let sent = store.sends_for(&job.key).unwrap();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].item, format!("P-{}", root.id));
    }

    #[test]
    fn ratified_from_a_role_the_decision_is_not_addressed_to_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let error = refusal(reply(
            &store,
            "switchyard",
            post.id,
            &format!("RATIFIED {}", post.id),
        ));
        assert!(
            error.contains("only flywheel, the role it is addressed to"),
            "{error}"
        );
        assert!(matches!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Awaiting(_)
        ));
    }

    #[test]
    fn ratified_from_the_author_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let error = refusal(reply(
            &store,
            "surveyor",
            post.id,
            &format!("RATIFIED {}", post.id),
        ));
        assert!(
            error.contains("never ratifies or objects to its own"),
            "{error}"
        );
    }

    #[test]
    fn ratified_or_objection_from_a_lane_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        for word in ["RATIFIED", "OBJECTION"] {
            let error = refusal(reply(
                &store,
                "t-7",
                post.id,
                &format!("{word} {}", post.id),
            ));
            assert!(error.contains("a lane never does"), "{word}: {error}");
        }
    }

    #[test]
    fn ratified_on_a_minor_decision_makes_it_major_and_ratified() {
        // D-1081-1: a decision posted without --major that changes a
        // pipeline rule, ratified by another role.
        let (store, clock) = roles_store_with_clock();
        let id = ticket(&store, "subject", &[]).id;
        let post = headed(
            &store,
            &decision(
                "surveyor",
                Some("flywheel"),
                Some(id),
                "DECISION-tokens-1: change the pipeline rule for review rounds.",
            ),
            None,
        )
        .unwrap();
        assert!(!post.decision.as_ref().unwrap().major);
        // The decider ratifying its own decision stays refused.
        let error = refusal(reply(
            &store,
            "surveyor",
            post.id,
            "RATIFIED DECISION-tokens-1",
        ));
        assert!(
            error.contains("never ratifies or objects to its own"),
            "{error}"
        );
        // Any role but the decider, not only the one it is addressed to.
        // Time passes first, so the ratification's time differs from the post's.
        clock.advance(std::time::Duration::from_secs(60));
        let ratified = reply(&store, "switchyard", post.id, "RATIFIED DECISION-tokens-1").unwrap();
        let verdict: Option<String> = store
            .conn
            .query_row(
                "SELECT verdict FROM posts WHERE id = ?1",
                [ratified.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(verdict.as_deref(), Some("ratified"));
        let post = store.post(post.id).unwrap();
        assert!(post.decision.as_ref().unwrap().major);
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Stands
        );
        // It stood from its posting: ratifying it is not a new instruction.
        assert_eq!(store.decision_in_force_at(&post).unwrap(), post.at);
        let error = refusal(reply(
            &store,
            "flywheel",
            post.id,
            "RATIFIED DECISION-tokens-1",
        ));
        assert!(error.contains("ratified already"), "{error}");
    }

    #[test]
    fn ratified_on_a_ratified_decision_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let line = format!("RATIFIED {}", post.id);
        reply(&store, "flywheel", post.id, &line).unwrap();
        let error = refusal(reply(&store, "flywheel", post.id, &line));
        assert!(error.contains("ratified already"), "{error}");
    }

    #[test]
    fn ratified_on_an_objected_decision_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        reply(
            &store,
            "switchyard",
            post.id,
            &format!("OBJECTION {}\nNo.", post.id),
        )
        .unwrap();
        let error = refusal(reply(
            &store,
            "flywheel",
            post.id,
            &format!("RATIFIED {}", post.id),
        ));
        assert!(error.contains("--replaces"), "{error}");
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Objected
        );
    }

    #[test]
    fn ratified_or_objection_on_a_replaced_decision_is_refused() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let old = post(
            &store,
            &decision("surveyor", Some("flywheel"), Some(id), "Old."),
        )
        .unwrap();
        let replaces = NewReach {
            replaces: Some(old.id),
            ..NewReach::default()
        };
        headed(
            &store,
            &decision("surveyor", Some("flywheel"), Some(id), "New."),
            Some(&replaces),
        )
        .unwrap();
        for word in ["RATIFIED", "OBJECTION"] {
            let error = refusal(reply(
                &store,
                "flywheel",
                old.id,
                &format!("{word} {}", old.id),
            ));
            assert!(error.contains("replaced it"), "{word}: {error}");
        }
    }

    #[test]
    fn a_verdict_naming_another_decision_or_no_id_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        let error = refusal(reply(&store, "flywheel", post.id, "RATIFIED 99999"));
        assert!(error.contains("not about decision P-99999"), "{error}");
        let error = refusal(reply(&store, "flywheel", post.id, "OBJECTION to all of it"));
        assert!(
            error.contains("exactly `OBJECTION <decision id>`"),
            "{error}"
        );
    }

    #[test]
    fn objection_from_the_author_is_refused() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), None).unwrap();
        let error = refusal(reply(
            &store,
            "surveyor",
            post.id,
            &format!("OBJECTION {}", post.id),
        ));
        assert!(error.contains("its own decision"), "{error}");
    }

    #[test]
    fn an_objection_to_a_minor_decision_leaves_it_in_force_and_its_author_owes() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), None).unwrap();
        // Switchyard is not subscribed to the topic, and may still object.
        let objection = reply(
            &store,
            "switchyard",
            post.id,
            &format!("OBJECTION {}\nToo wide.", post.id),
        )
        .unwrap();
        assert_eq!(
            (objection.addressee.as_str(), &objection.tags[..]),
            ("all", &["surveyor".to_string()][..])
        );
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Stands
        );
        assert!(waits(&store, post.id, "surveyor"));
        assert_eq!(
            store
                .ticket_decision_posts(post.ticket.unwrap())
                .unwrap()
                .len(),
            1
        );
        // The author answers; the same role objects again: the third role
        // is addressed, subscribed, and the post waits on it.
        reply(
            &store,
            "surveyor",
            post.id,
            "It stays: the ticket needs it.",
        )
        .unwrap();
        let again = reply(
            &store,
            "switchyard",
            post.id,
            &format!("OBJECTION {}\nStill.", post.id),
        )
        .unwrap();
        assert_eq!(
            (again.addressee.as_str(), &again.tags[..]),
            ("all", &["flywheel".to_string()][..])
        );
        assert!(
            store
                .subscribers(post.id)
                .unwrap()
                .contains(&"flywheel".to_string())
        );
        assert!(waits(&store, post.id, "flywheel"));
    }

    #[test]
    fn an_objection_to_a_ratified_major_decision_makes_its_author_owe() {
        let store = roles_store();
        let post = decide(&store, "surveyor", Some("flywheel"), Some(major())).unwrap();
        reply(
            &store,
            "flywheel",
            post.id,
            &format!("RATIFIED {}", post.id),
        )
        .unwrap();
        let objection = reply(
            &store,
            "switchyard",
            post.id,
            &format!("OBJECTION {}", post.id),
        )
        .unwrap();
        assert_eq!(
            (objection.addressee.as_str(), &objection.tags[..]),
            ("all", &["surveyor".to_string()][..])
        );
        assert!(waits(&store, post.id, "surveyor"));
        assert_eq!(
            store.decision_standing(&post).unwrap(),
            DecisionStanding::Stands
        );
    }

    /// A running activation of the surveyor, as a row the posts it stamps
    /// can name.
    fn surveyor_activation(store: &Store) -> i64 {
        store
            .conn
            .query_row(
                "INSERT INTO activations (role, subject_kind, state, queued_at, started_at)
                 VALUES ('surveyor', 'due', 'running', 0, 0) RETURNING id",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_note_from_an_activation_with_its_read_at_line_is_recorded() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let activation = surveyor_activation(&store);
        let store = store.with_activation(activation, "surveyor");
        for text in [
            "Probe headline\nRead at: none.",
            "Probe headline\nRead at e6d50d6620a2.",
        ] {
            let note = store.note(id, "surveyor", text, None);
            assert!(note.is_ok(), "{text}: {:?}", note.err());
        }
    }

    #[test]
    fn a_note_puts_its_read_at_line_under_its_headline() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let activation = surveyor_activation(&store);
        let store = store.with_activation(activation, "surveyor");
        let note = store
            .note(
                id,
                "surveyor",
                "Probe headline\nRead at e6d50d6620a2.\nWhy.",
                None,
            )
            .unwrap();
        assert_eq!(
            note.body,
            format!(
                "A note for the next job on {id}\nRead at e6d50d6620a2.\n\nProbe headline\nWhy."
            )
        );
        let first = store
            .note(id, "surveyor", "Read at: none.\nProbe headline\nWhy.", None)
            .unwrap();
        assert_eq!(
            first.body,
            format!("A note for the next job on {id}\nRead at: none.\n\nProbe headline\nWhy.")
        );
        let solo = store.note(id, "surveyor", "Read at e6d50d6620a2.", None);
        assert!(solo.is_ok(), "{:?}", solo.err());
        let refused = store.note(id, "surveyor", "Probe headline\nWhy.\nRead at: none.", None);
        assert!(refused.is_err());
    }

    #[test]
    fn a_decision_from_an_activation_without_its_read_at_line_is_refused() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let store = store.with_activation(1, "surveyor");
        for body in [
            "The rule.",
            "Read at abc.\nThe rule.",
            "Read at 0123456789abcdef.\nX.",
        ] {
            let error = refusal(post(
                &store,
                &decision("surveyor", Some("flywheel"), Some(id), body),
            ));
            assert!(error.contains("`Read at: none.`"), "{body}: {error}");
        }
        assert!(reads_at("Read at 0123456789ab.\nThe rule."));
        assert!(reads_at("Read at: none.\nThe rule."));
        assert!(reads_at("Keep the rule\nRead at: none.\nThe rule."));
        assert!(!reads_at("Keep the rule\nWhy.\nRead at: none."));
        // Outside an activation the line is not asked for.
        let plain = store.without_activation();
        post(
            &plain,
            &decision("surveyor", Some("flywheel"), Some(id), "The rule."),
        )
        .unwrap();
    }

    #[test]
    fn a_repo_decision_replacing_another_leaves_it_live_until_ratified() {
        let store = roles_store();
        let id = ticket(&store, "subject", &[]).id;
        let write = |replaces: Option<i64>| {
            let asked = NewReach {
                replaces,
                major: true,
                ..repo_reach("docs/a.md")
            };
            headed(
                &store,
                &decision("surveyor", Some("flywheel"), Some(id), "Rule."),
                Some(&asked),
            )
            .unwrap()
        };
        let state = |post: &Post| {
            store
                .repo_decisions(None, None)
                .unwrap()
                .into_iter()
                .find(|decision| decision.post.id == post.id)
                .unwrap()
                .state
        };
        let old = write(None);
        assert_eq!(state(&old), RepoDecisionState::Awaiting);
        reply(&store, "flywheel", old.id, &format!("RATIFIED {}", old.id)).unwrap();
        assert_eq!(state(&old), RepoDecisionState::Pending);
        let new = write(Some(old.id));
        assert_eq!(state(&new), RepoDecisionState::Awaiting);
        assert_eq!(state(&old), RepoDecisionState::Pending);
        reply(&store, "flywheel", new.id, &format!("RATIFIED {}", new.id)).unwrap();
        assert_eq!(state(&old), RepoDecisionState::Replaced);
        // An objected one is shown nowhere and goes on only by --replaces.
        let objected = write(None);
        reply(
            &store,
            "switchyard",
            objected.id,
            &format!("OBJECTION {}", objected.id),
        )
        .unwrap();
        assert_eq!(state(&objected), RepoDecisionState::Objected);
        assert!(
            !store
                .live_repo_decisions(crate::store::reach::tests::REPO)
                .unwrap()
                .iter()
                .any(|decision| decision.post.id == objected.id)
        );
        write(Some(objected.id));
    }

    #[test]
    fn a_second_major_decision_replacing_the_same_one_is_refused_while_the_first_awaits() {
        let store = roles_store();
        let old = decide(&store, "surveyor", Some("flywheel"), None).unwrap();
        let replacing = |sender: &str, to: &str| {
            let ticket = old.ticket;
            let mut new = decision(sender, Some(to), ticket, "Read at: none.\nNew rule.");
            new.ticket = ticket;
            store.new_post_with(
                &new,
                &[],
                (None, None),
                Some(&NewReach {
                    major: true,
                    replaces: Some(old.id),
                    ..NewReach::default()
                }),
            )
        };
        replacing("flywheel", "surveyor").unwrap();
        let error = refusal(replacing("switchyard", "surveyor"));
        assert!(error.contains("awaits its ratifier"), "{error}");
    }
}
