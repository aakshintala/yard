//! Immutable outside GitHub drafts and the owner's manual handoff.
//! Edit for draft validation, exact approval and fallback; never posts to GitHub.

use super::{
    AnswerSubject, KeepItem, NewPost, OWNER, Post, PostKind, QuestionBody, Store, StoreError,
};
use serde::{Deserialize, Serialize};

const TOPIC: &str = "Outside GitHub";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OutsideDraft {
    pub repo: String,
    pub login: String,
    pub title: Option<String>,
    pub issue: Option<u64>,
    pub text: String,
    pub why: Option<String>,
}

impl OutsideDraft {
    pub(crate) fn question(&self) -> String {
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
                 "body": ["Prepare the manual GitHub link or text to paste. Nothing is posted automatically."]},
                {"key": "B", "label": "Don't post", "recommended": false,
                 "body": ["Do not prepare a post. A changed draft needs a new ask."]}
            ], "recommendation": "Read the whole draft and check the posting login before choosing."
        }).to_string()
    }

    pub(crate) fn from_body(body: &str) -> Option<Self> {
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

    fn fallback(&self) -> String {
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

pub(crate) fn outside_question(body: &str) -> bool {
    QuestionBody::parse(body).is_ok_and(|q| q.topic == TOPIC)
}

impl Store {
    /// The generated handoff is already covered by the owner's answer.
    pub(crate) fn outside_silent(&self, post: &Post) -> Result<bool, StoreError> {
        let Some(root) = post.topic else {
            return Ok(false);
        };
        Ok(post.sender == "yardd"
            && post.body.starts_with("Nothing has been posted.")
            && outside_question(&self.post(root)?.body))
    }

    /// Every write path, including ordinary `post`, checks a reserved outside question.
    pub(crate) fn check_outside(&self, new: &NewPost) -> Result<(), StoreError> {
        if new.kind == PostKind::Answer
            && let Some(id) = new.reply_to
            && let Ok(root) = self.topic_root(id)
            && outside_question(&root.body)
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
        if self
            .routing
            .repo_roles
            .keys()
            .any(|repo| repo.eq_ignore_ascii_case(&d.repo))
            || self
                .routing
                .repo_triage
                .keys()
                .any(|repo| repo.eq_ignore_ascii_case(&d.repo))
        {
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
                    self.token_by_hash(&crate::service::actor::hash(word)),
                    Ok(Some(_))
                )
            };
            let held = self
                .held
                .as_ref()
                .map(|tokens| tokens.held(self.now()))
                .unwrap_or_default();
            let redactor = self.redactor.as_ref().unwrap_or(&known);
            let (clean, masks) = redactor.redact_hosts_counted(text, &held, &issued, true);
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

    pub(crate) fn outside_approved(&self, root: i64) -> Result<bool, StoreError> {
        let question = self.post(root)?;
        if question.kind != PostKind::Question || !outside_question(&question.body) {
            return Ok(false);
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE topic = ?1 AND kind = 'answer'
             AND sender = 'owner' AND body = 'A. Post it')",
            [root],
            |row| row.get(0),
        )?)
    }

    /// Called inside the answer transaction. An ordinary reply or a relayed answer does nothing.
    pub(crate) fn outside_handoff(&self, post: &Post) -> Result<(), StoreError> {
        if post.kind != PostKind::Answer || post.sender != OWNER || post.body != "A. Post it" {
            return Ok(());
        }
        let Some(root) = post.topic else {
            return Ok(());
        };
        let question = self.post(root)?;
        let Some(draft) = OutsideDraft::from_body(&question.body) else {
            return Ok(());
        };
        if !self.approves(AnswerSubject::Topic(root), KeepItem::Credentials)? {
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
}
