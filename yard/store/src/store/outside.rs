//! Immutable outside GitHub drafts, approval, and durable posting fences.
//! Edit for draft validation, exact approval and delivery records; network writes belong to the service.

use super::{
    AnswerSubject, KeepItem, NewPost, OWNER, Post, PostKind, QuestionBody, Store, StoreError,
};
use serde::{Deserialize, Serialize};

const TOPIC: &str = "Outside GitHub";
const PENDING: &str = "Outside GitHub posting approved; awaiting one attempt.";
const INTENT: &str = "Outside GitHub send intent recorded; this draft will not be retried.";
const FINISHED: &str = "Outside GitHub posting attempt finished.";
pub const UNCERTAIN: &str =
    "May have been posted, look before asking again. Yard will not retry this draft.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutsideDraft {
    pub repo: String,
    pub login: String,
    pub title: Option<String>,
    pub issue: Option<u64>,
    pub text: String,
    pub why: Option<String>,
}

impl OutsideDraft {
    pub fn question(&self) -> String {
        let destination = match (&self.title, self.issue) {
            (Some(title), _) => format!("New issue title: {title}"),
            (_, Some(issue)) => format!(
                "Comment on: https://github.com/{}/issues/{issue}",
                self.repo
            ),
            _ => String::new(),
        };
        serde_json::json!({
            "topic": TOPIC, "keep_list": true, "title": "Post this outside GitHub draft?",
            "context": [format!("Repository: {}", self.repo), format!("Login: {}", self.login),
                destination, format!("Exact text:\n{}", self.text),
                format!("Private explanation:\n{}", self.why.as_deref().unwrap_or_default())],
            "options": [
                {"key": "A", "label": "Post it", "recommended": false,
                 "body": ["Post this exact draft once if the optional owner key is available; otherwise prepare the manual GitHub link or text to paste."]},
                {"key": "B", "label": "Don't post", "recommended": false,
                 "body": ["Do not prepare a post. A changed draft needs a new ask."]}
            ], "recommendation": "Read the whole draft and check the posting login before choosing."
        }).to_string()
    }

    pub fn from_body(body: &str) -> Option<Self> {
        let q = QuestionBody::parse(body).ok()?;
        if q.topic != TOPIC || q.context.len() != 5 {
            return None;
        }
        let repo = q.context[0].strip_prefix("Repository: ")?.to_string();
        let login = q.context[1].strip_prefix("Login: ")?.to_string();
        let (title, issue) = if let Some(title) = q.context[2].strip_prefix("New issue title: ") {
            (Some(title.to_string()), None)
        } else {
            let prefix = format!("Comment on: https://github.com/{repo}/issues/");
            (
                None,
                Some(q.context[2].strip_prefix(&prefix)?.parse().ok()?),
            )
        };
        Some(Self {
            repo,
            login,
            title,
            issue,
            text: q.context[3].strip_prefix("Exact text:\n")?.to_string(),
            why: Some(
                q.context[4]
                    .strip_prefix("Private explanation:\n")?
                    .to_string(),
            ),
        })
    }

    pub fn fallback(&self) -> String {
        if let Some(title) = &self.title {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("title", title)
                .append_pair("body", &self.text)
                .finish();
            let base = format!("https://github.com/{}/issues/new", self.repo);
            let link = format!("{base}?{query}");
            if link.len() > 6_000 {
                let title_query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("title", title)
                    .finish();
                format!(
                    "Nothing has been posted. Sign in as {}, open {base}?{title_query}, and paste this exact text:\n\n{}",
                    self.login, self.text
                )
            } else {
                format!(
                    "Nothing has been posted. Open this link, check that you are signed in as {}, and press Create:\n{link}",
                    self.login
                )
            }
        } else {
            format!(
                "Nothing has been posted. Sign in as {}, open https://github.com/{}/issues/{}, and paste this exact comment:\n\n{}",
                self.login,
                self.repo,
                self.issue.unwrap_or_default(),
                self.text
            )
        }
    }
}

pub fn outside_question(body: &str) -> bool {
    QuestionBody::parse(body).is_ok_and(|q| q.topic == TOPIC)
}

/// SQL: the answer `a` is to question ?1 of topic ?2: it replies to that
/// question inside the thread, or, for the root, to no question inside it.
const ANSWERS: &str = "a.topic = ?2 AND a.kind = 'answer' AND a.sender = 'owner'
     AND a.body = 'A. Post it' AND (a.reply_to = ?1 OR (?1 = ?2 AND NOT EXISTS (
         SELECT 1 FROM posts i WHERE i.id = a.reply_to AND i.kind = 'question'
           AND i.topic IS NOT NULL)))";

impl Store {
    /// The question a reply or answer `post` is about: the question inside
    /// the thread it replies to, else the thread's root. `None` for a post
    /// in no thread.
    pub(super) fn question_replied(&self, post: &Post) -> Result<Option<Post>, StoreError> {
        let Some(root) = post.topic else {
            return Ok(None);
        };
        if let Some(id) = post.reply_to {
            let named = self.post(id)?;
            if named.kind == PostKind::Question && named.topic.is_some() {
                return Ok(Some(named));
            }
        }
        self.post(root).map(Some)
    }

    /// Write `body` as a step in posting the draft `question` holds. The
    /// step of a question inside a thread replies to it, so each draft in a
    /// thread has its own; a root's names no post, as every one of old does.
    fn outside_step(&self, question: &Post, body: &str) -> Result<(), StoreError> {
        match question.topic {
            None => self.topic_event(question, None, body.into())?,
            Some(root) => self.topic_event(&self.post(root)?, Some(question.id), body.into())?,
        };
        Ok(())
    }

    /// Whether posting the draft of `question` has reached the step `body`.
    fn outside_reached(&self, question: &Post, body: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM posts WHERE topic = ?1 AND kind = 'event'
             AND sender = 'yardd' AND body = ?2 AND COALESCE(reply_to, topic) = ?3)",
            rusqlite::params![question.topic.unwrap_or(question.id), body, question.id],
            |r| r.get(0),
        )?)
    }

    /// The generated handoff is already covered by the owner's answer.
    pub fn outside_silent(&self, post: &Post) -> Result<bool, StoreError> {
        if post.sender != "yardd" || !post.body.starts_with("Nothing has been posted.") {
            return Ok(false);
        }
        Ok(self
            .question_replied(post)?
            .is_some_and(|question| outside_question(&question.body)))
    }

    /// Every write path, including ordinary `post`, checks a reserved outside question.
    pub fn check_outside(&self, new: &NewPost) -> Result<(), StoreError> {
        if new.kind == PostKind::Answer
            && let Some(id) = new.reply_to
            && let Ok(root) = self.topic_root(id)
            && let named = self.post(id)?
            && outside_question(
                if named.kind == PostKind::Question && named.topic.is_some() {
                    &named.body
                } else {
                    &root.body
                },
            )
            && new.sender == OWNER
            && self.caller.as_deref().is_some_and(|caller| caller != OWNER)
        {
            return Err(StoreError::Board(
                "outside draft approval needs the owner's own answer".into(),
            ));
        }
        if new.kind != PostKind::Question || !outside_question(&new.body) {
            return Ok(());
        }
        let bad = |why: &str| StoreError::Board(format!("outside draft refused: {why}"));
        if !self.routing.roles.contains(&new.sender)
            || self
                .caller
                .as_deref()
                .is_some_and(|caller| caller != new.sender)
        {
            return Err(bad("only the asking role may submit its draft"));
        }
        let d = OutsideDraft::from_body(&new.body).ok_or_else(|| bad("invalid draft"))?;
        let q = QuestionBody::parse(&new.body).map_err(|_| bad("invalid question"))?;
        let canonical = QuestionBody::parse(&d.question()).map_err(|_| bad("invalid draft"))?;
        if q != canonical {
            return Err(bad(
                "the draft and its Post it / Don't post choices must be unchanged",
            ));
        }
        let part = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && s != "."
                && s != ".."
        };
        let pieces: Vec<_> = d.repo.split('/').collect();
        if pieces.len() != 2 || !pieces.iter().all(|s| part(s)) || !part(&d.login) {
            return Err(bad("give a GitHub owner/name and login, not a URL"));
        }
        if self.outside_repo_configured(&d.repo) {
            return Err(bad("configured repositories use the App, not outside asks"));
        }
        if d.title.as_ref().is_some_and(|s| s.trim().is_empty())
            || d.issue == Some(0)
            || d.title.is_some() == d.issue.is_some()
        {
            return Err(bad("give one nonempty title or positive issue number"));
        }
        let lower = d.text.to_ascii_lowercase();
        if !(lower.contains("ai-written") || lower.contains("ai written"))
            || !d
                .text
                .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .any(|word| word == new.sender)
        {
            return Err(bad("text must say AI-written and name the asking role"));
        }
        // Refuse rather than silently change the bytes the owner will approve.
        let known = crate::values::redact::Known::new(vec![], None, vec![]);
        for text in [
            &d.repo,
            &d.login,
            d.title.as_deref().unwrap_or_default(),
            &d.text,
        ] {
            let issued = |word: &str| {
                matches!(
                    self.token_by_hash(&crate::local_effects::hash(word)),
                    Ok(Some(_))
                )
            };
            let held = self
                .held
                .as_ref()
                .map(|tokens| tokens.held(self.now()))
                .unwrap_or_default();
            let redactor = self.redactor.as_ref().unwrap_or(&known);
            let (clean, masks) = redactor
                .redact_hosts_counted(text, &held, &issued, true)
                .inspect_err(|_| self.remover_failed())?;
            if clean != text {
                return Err(bad(&format!(
                    "private data: {}",
                    masks.summary().join(", ")
                )));
            }
            if text.split_whitespace().any(|word| {
                word.contains('@')
                    && word
                        .split_once('@')
                        .is_some_and(|(a, b)| !a.is_empty() && b.contains('.'))
            }) {
                return Err(bad("private data: email address"));
            }
        }
        Ok(())
    }

    pub fn outside_repo_configured(&self, name: &str) -> bool {
        self.routing
            .repo_roles
            .keys()
            .chain(self.routing.repo_triage.keys())
            .any(|repo| repo.eq_ignore_ascii_case(name))
    }

    /// Whether the owner pressed **Post it** on the draft `question`: its own
    /// id, never that of the thread it is in.
    pub fn outside_approved(&self, question: i64) -> Result<bool, StoreError> {
        let question = self.post(question)?;
        if question.kind != PostKind::Question || !outside_question(&question.body) {
            return Ok(false);
        }
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM posts a WHERE {ANSWERS})"),
            [question.id, question.topic.unwrap_or(question.id)],
            |row| row.get(0),
        )?)
    }

    /// Called inside the answer transaction. An ordinary reply or a relayed answer does nothing.
    pub fn outside_handoff(&self, post: &Post) -> Result<(), StoreError> {
        if post.kind != PostKind::Answer || post.sender != OWNER || post.body != "A. Post it" {
            return Ok(());
        }
        let Some(question) = self.question_replied(post)? else {
            return Ok(());
        };
        let Some(draft) = OutsideDraft::from_body(&question.body) else {
            return Ok(());
        };
        if !self.approves(AnswerSubject::Topic(question.id), KeepItem::Credentials)? {
            return Ok(());
        }
        // Old manual-only asks never acquire automatic-post authority on upgrade.
        let automatic =
            QuestionBody::parse(&question.body).ok() == QuestionBody::parse(&draft.question()).ok();
        if self.routing.outside_posts && automatic {
            self.outside_step(&question, PENDING)?;
            return Ok(());
        }
        self.new_post(&NewPost {
            sender: "yardd".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: question.ticket,
            reply_to: Some(question.id),
            body: draft.fallback(),
        })?;
        Ok(())
    }

    /// The questions whose approved draft has no finished attempt. SQL selects
    /// only those, not the board's history.
    pub fn outside_pending(&self, recovery: bool) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(p.reply_to, p.topic) FROM posts p WHERE p.kind = 'event' AND p.sender = 'yardd'
             AND p.body = ?1 AND NOT EXISTS (SELECT 1 FROM posts f WHERE f.topic = p.topic
               AND f.kind = 'event' AND f.sender = 'yardd' AND f.body = ?2
               AND f.reply_to IS p.reply_to)
             AND (?3 OR NOT EXISTS (SELECT 1 FROM posts i WHERE i.topic = p.topic
               AND i.kind = 'event' AND i.sender = 'yardd' AND i.body = ?4
               AND i.reply_to IS p.reply_to))",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![
                if recovery { INTENT } else { PENDING },
                FINISHED,
                recovery,
                INTENT
            ],
            |r| r.get(0),
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Commit before reaching the network. A competing sender cannot claim twice.
    pub fn outside_claim(&self, question: i64) -> Result<Option<OutsideDraft>, StoreError> {
        let tx = self.transaction()?;
        let question = self.post(question)?;
        let ready = self.outside_reached(&question, PENDING)?
            && !self.outside_reached(&question, INTENT)?
            && !self.outside_reached(&question, FINISHED)?;
        if !ready || !self.approves(AnswerSubject::Topic(question.id), KeepItem::Credentials)? {
            return Ok(None);
        }
        let Some(draft) = OutsideDraft::from_body(&question.body) else {
            return Ok(None);
        };
        self.outside_step(&question, INTENT)?;
        tx.commit()?;
        Ok(Some(draft))
    }

    /// The result and the asking role's wake-up are committed together.
    pub fn outside_finish(&self, question: i64, body: String) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let question = self.post(question)?;
        if self.outside_reached(&question, FINISHED)? {
            return Ok(());
        }
        let answer: i64 = self.conn.query_row(
            &format!("SELECT a.id FROM posts a WHERE {ANSWERS} ORDER BY a.id LIMIT 1"),
            [question.id, question.topic.unwrap_or(question.id)],
            |r| r.get(0),
        )?;
        self.new_post(&NewPost {
            sender: "yardd".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: question.ticket,
            reply_to: Some(question.id),
            body,
        })?;
        self.outside_step(&question, FINISHED)?;
        self.start_for_close_note(&self.post(answer)?, &question.sender)?;
        tx.commit()?;
        Ok(())
    }
}
