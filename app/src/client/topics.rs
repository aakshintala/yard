//! `GET /api/topics` in started order: a channel's threads, open and done (console-api.md,
//! Amendment 2026-12-05 (5) and 2026-12-06 (10)); and `POST /api/topics`, which starts a thread.
//!
//! [`start`] sends its JSON body as `Method::Json`.

use serde::Deserialize;
use serde_json::{Value, json};

use super::picture::{self, WriteError};
use super::{Fetch, Method, ReadError};

/// The channel a list is read for: General, or a piece of work or stream by its slug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Channel {
    General,
    Work(String),
}

/// The query of a channel's threads, by when each started, closed ones too.
pub(crate) fn query(channel: &Channel, before: Option<i64>) -> String {
    let mut q = match channel {
        Channel::General => "general=1".to_owned(),
        Channel::Work(slug) => format!("work={}", escape(slug)),
    };
    q += "&state=any&order=started";
    if let Some(before) = before {
        q += &format!("&before={before}");
    }
    q
}

/// A slug or typed words as one value of a query: letters, digits and `-_.` stay, and anything
/// else is escaped.
pub(crate) fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `GET <origin>/api/topics?<query>`: one page, 30 threads, the oldest first.
pub(crate) fn get(
    fetch: &dyn Fetch,
    origin: &str,
    channel: &Channel,
    before: Option<i64>,
) -> Result<Page, ReadError> {
    super::read(
        fetch,
        &format!("{origin}/api/topics?{}", query(channel, before)),
    )
}

/// The owner's threads, including General and Direct, for an unaddressed send whose triage
/// destination can be either. Ordered like the channel lists.
pub(crate) fn owner_threads(fetch: &dyn Fetch, origin: &str) -> Result<Page, ReadError> {
    super::read(
        fetch,
        &format!("{origin}/api/topics?state=any&order=started"),
    )
}

/// A page of threads, as the channel and the role's page read them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Page {
    pub(crate) topics: Vec<Row>,
    /// Pass as `before` for the page of older threads; none on the last.
    #[serde(default)]
    pub(crate) next_before: Option<i64>,
    /// Every thread the owner shares with a role, on every page: only on
    /// `?state=any&role=<name>`.
    #[serde(default)]
    pub(crate) total: Option<u64>,
    /// On a role's Direct page, the standing topic with the owner (console-api.md, `GET
    /// /api/direct/{role}`): its posts are the conversation, not a thread. None on a channel.
    #[serde(default)]
    pub(crate) standing: Option<u64>,
    /// A channel's unread threads over every page (console-api.md, `GET /api/topics`); none
    /// from a console that does not say, and on a read that is not a channel's.
    #[serde(default)]
    pub(crate) unread: Option<Unread>,
    /// On a role's Direct page, each top-level message of the standing topic that has a thread
    /// (console-api.md, `GET /api/direct/{role}`, D-998-1). Empty on a channel.
    #[serde(default)]
    pub(crate) threads: Vec<DmThread>,
    /// On a role's Direct page, the messages that hold the owner's unread mark, one with no
    /// reply too. Empty on a channel.
    #[serde(default)]
    pub(crate) marked: Vec<u64>,
}

/// A thread inside the Direct conversation, rooted at one of its messages.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct DmThread {
    /// The message it is rooted at.
    pub(crate) root: u64,
    pub(crate) replies: u32,
    pub(crate) last_at: i64,
    /// Up to three senders other than the owner, the latest first.
    #[serde(default)]
    pub(crate) repliers: Vec<String>,
    /// Its posts the owner has not seen.
    #[serde(default)]
    pub(crate) unread: u32,
    /// It holds the owner's unread mark.
    #[serde(default)]
    pub(crate) marked: bool,
}

/// The unread threads of a whole channel: how many, and the root of the oldest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) struct Unread {
    pub(crate) count: u32,
    pub(crate) oldest: Option<u64>,
}

/// One thread as an entry draws it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Row {
    pub(crate) id: u64,
    /// The root's reactions, as a post's.
    #[serde(default)]
    pub(crate) reactions: Vec<super::reactions::Reaction>,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default, rename = "for")]
    pub(crate) for_names: Vec<String>,
    #[serde(default)]
    pub(crate) fyi: Vec<String>,
    /// `open` or `closed`. The app draws both alike: threads never close in it (app.md).
    pub(crate) state: String,
    /// When it started, in milliseconds since 1970 UTC.
    pub(crate) at: i64,
    pub(crate) last_at: i64,
    #[serde(default)]
    pub(crate) activity: Vec<super::thread::Activity>,
    /// Where each role taking part is to run and runs, for this thread.
    #[serde(default)]
    pub(crate) role_machines: Vec<super::machines::InThread>,
    /// Who started it.
    #[serde(default)]
    pub(crate) from: Option<String>,
    /// The root's channel, absent for General and Direct.
    #[serde(default)]
    pub(crate) work: Option<String>,
    #[serde(default)]
    pub(crate) replies: u32,
    #[serde(default)]
    pub(crate) owes: Vec<String>,
    #[serde(default)]
    pub(crate) root_text: String,
    #[serde(default)]
    pub(crate) root_more: bool,
    /// On the owner's root, each role that has picked it up (console-api.md,
    /// `topics[].root_picked_up`); none from a server without the field.
    #[serde(default)]
    pub(crate) root_picked_up: Option<Vec<super::thread::PickedUp>>,
    #[serde(default)]
    pub(crate) root_picked_up_by_all: bool,
    /// The root has been edited (console-api.md, `topics[].root_edited`).
    #[serde(default)]
    pub(crate) root_edited: bool,
    /// The root's files, in the shape of a post's (console-api.md, `topics[].root_files`).
    #[serde(default)]
    pub(crate) root_files: Vec<super::files::File>,
    /// Who is subscribed to the thread, the owner included: the marks of its reply line.
    #[serde(default)]
    pub(crate) subscribers: Vec<String>,
    #[serde(default)]
    pub(crate) unread: bool,
    /// It holds the owner's unread mark, which reading it on screen never clears.
    #[serde(default)]
    pub(crate) marked: bool,
    /// The newest post's id, which Mark read sends as seen.
    #[serde(default)]
    pub(crate) last_id: Option<u64>,
    /// Where the thread is placed, as the thread read's `place` (console-api.md, `topics[].place`);
    /// `Direct` for a Direct conversation itself, `Direct · <role>` for a thread inside one.
    #[serde(default)]
    pub(crate) place: Option<String>,
    /// On a stand-up's thread, where its text is from (console-api.md, Stand-ups).
    #[serde(default)]
    pub(crate) standup: Option<RowStandup>,
    /// The ticket its root is about.
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    /// The current title of the root's ticket; none without a ticket the console can read.
    #[serde(default)]
    pub(crate) ticket_title: Option<String>,
}

/// The `standup` of a stand-up's entry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct RowStandup {
    /// The post `root_text` is from; none while it is a fixed line.
    #[serde(default)]
    pub(crate) post: Option<u64>,
    /// That post's sender and time; none with no post, or from a server without them.
    #[serde(default)]
    pub(crate) post_sender: Option<String>,
    #[serde(default)]
    pub(crate) post_at: Option<i64>,
}

impl Row {
    /// The post its text is from, when the read names one: a stand-up's entry does, and any
    /// other's is its thread's first.
    pub(crate) fn text_post(&self) -> Option<u64> {
        self.standup.as_ref().and_then(|s| s.post)
    }

    /// Who wrote the text its entry shows: a stand-up's names them, and any other's is the
    /// root's.
    pub(crate) fn text_sender(&self) -> &str {
        let named = self.standup.as_ref().and_then(|s| s.post_sender.as_deref());
        named.or(self.from.as_deref()).unwrap_or("owner")
    }

    /// When that text was written.
    pub(crate) fn text_at(&self) -> i64 {
        self.standup
            .as_ref()
            .and_then(|s| s.post_at)
            .unwrap_or(self.at)
    }

    /// The owner owes in it.
    pub(crate) fn needs_you(&self) -> bool {
        self.owes.iter().any(|o| o == "owner")
    }

    /// It holds posts the owner has not seen.
    pub(crate) fn new_replies(&self) -> bool {
        self.unread
    }
}

/// `POST <origin>/api/seen?in=<within>`: marks every thread in a channel or role's page read.
/// `within` is a work's slug, `general`, or `role:<name>`.
pub(crate) fn seen(fetch: &dyn Fetch, origin: &str, within: &str) -> Result<(), WriteError> {
    let url = format!("{origin}/api/seen?in={}", escape(within));
    picture::write(fetch, Method::Post, &url, &[]).map(|_| ())
}

/// `POST <origin>/api/seen?in=inbox`: marks every thread of the Inbox's Unread list read, up
/// to the post `through`. `mark` is the Inbox read's: unread marks made since that read stay.
pub(crate) fn seen_inbox(
    fetch: &dyn Fetch,
    origin: &str,
    through: u64,
    mark: u64,
) -> Result<(), WriteError> {
    let url = format!("{origin}/api/seen?in=inbox");
    let body = serde_json::json!({ "through": through, "mark": mark }).to_string();
    picture::write(fetch, Method::Json, &url, body.as_bytes()).map(|_| ())
}

/// `to` of a new thread: one role, or several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum To {
    One(String),
    Many(Vec<String>),
}

/// The body of `POST /api/topics`, as the picks in the box give it (console-api.md, Amendment
/// 2026-12-07 (17), "Where a new thread goes").
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct NewThread {
    pub(crate) text: String,
    pub(crate) work: Option<String>,
    pub(crate) to: Option<To>,
    pub(crate) tags: Vec<String>,
    pub(crate) cc: Vec<String>,
    /// Skills selected in the message; each is sent at most once.
    pub(crate) skills: Vec<String>,
    /// The ids of the files uploaded for it.
    pub(crate) files: Vec<u64>,
    /// The owner's picks; `None` is Auto, which is sent as nothing.
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

impl NewThread {
    pub(crate) fn body(&self) -> Value {
        let to = match &self.to {
            None => Value::Null,
            Some(To::One(role)) => json!(role),
            Some(To::Many(roles)) => json!(roles),
        };
        let mut body = json!({
            "text": self.text,
            "work": self.work,
            "to": to,
            "tags": self.tags,
            "files": self.files,
        });
        if !self.skills.is_empty() {
            let mut unique = Vec::new();
            for skill in &self.skills {
                if !unique.contains(&skill) {
                    unique.push(skill);
                }
            }
            body["skills"] = json!(unique);
        }
        if let Some(model) = &self.model {
            body["model"] = json!(model);
        }
        if let Some(effort) = &self.effort {
            body["effort"] = json!(effort);
        }
        body
    }
}

/// `POST <origin>/api/topics`: starts the thread.
pub(crate) fn start(fetch: &dyn Fetch, origin: &str, new: &NewThread) -> Result<(), WriteError> {
    let body = new.body().to_string();
    picture::write(
        fetch,
        Method::Json,
        &format!("{origin}/api/topics"),
        body.as_bytes(),
    )
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn a_channel_reads_its_threads_open_and_done_in_started_order() {
        let fake = Fake::console();
        let page = get(&fake, ORIGIN, &Channel::Work("identities".into()), None).unwrap();
        assert_eq!(
            fake.asked(),
            [format!(
                "{ORIGIN}/api/topics?work=identities&state=any&order=started"
            )]
        );
        let ids: Vec<u64> = page.topics.iter().map(|t| t.id).collect();
        assert_eq!(ids, [10, 75, 80, 85]);
        assert_eq!(page.topics[2].state, "closed");
        assert_eq!(page.next_before, None);
    }

    #[test]
    fn general_holds_the_threads_with_no_channel_that_are_not_direct() {
        let page = get(&Fake::console(), ORIGIN, &Channel::General, None).unwrap();
        let ids: Vec<u64> = page.topics.iter().map(|t| t.id).collect();
        assert_eq!(ids, [60, 70]);
    }

    #[test]
    fn an_older_page_is_asked_for_before_the_oldest() {
        let fake = Fake::console();
        let _ = get(&fake, ORIGIN, &Channel::General, Some(60));
        assert_eq!(
            fake.asked(),
            [format!(
                "{ORIGIN}/api/topics?general=1&state=any&order=started&before=60"
            )]
        );
    }

    #[test]
    fn a_closed_thread_still_needs_you_and_holds_unread_posts() {
        let mut row: Row = serde_json::from_value(json!({
            "id": 1, "title": "t", "state": "closed", "at": 0, "last_at": 0,
            "owes": ["owner"], "unread": true
        }))
        .unwrap();
        assert!(row.needs_you() && row.new_replies());
        row.state = "open".into();
        assert!(row.needs_you() && row.new_replies());
    }

    #[test]
    fn a_new_thread_is_sent_as_json() {
        let fake = Fake::console();
        let new = NewThread {
            text: "@surveyor hi /review /review".into(),
            to: Some(To::One("surveyor".into())),
            skills: vec!["review".into(), "review".into()],
            ..NewThread::default()
        };
        start(&fake, ORIGIN, &new).unwrap();
        let written = fake.written();
        assert_eq!(written[0].0, Method::Json);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/topics"));
        let body: Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            body,
            json!({"text": "@surveyor hi /review /review", "work": null, "to": "surveyor", "tags": [], "files": [], "skills": ["review"]})
        );
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"bad","detail":"no role is named x"}"#,
        );
        assert_eq!(
            start(&fake, ORIGIN, &new),
            Err(WriteError::Refused("no role is named x".into()))
        );
    }
}
