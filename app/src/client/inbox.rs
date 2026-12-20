//! `GET /api/inbox`: Inbox's two sections, Needs you and Unread (console-api.md, Read endpoints,
//! Inbox). The app reads its `unread` list; Needs you still comes from `GET /api/needs-you`.
//! The server read is t-485's; until it lands a console answers 404 and Unread reads as unknown.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/inbox`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Inbox, ReadError> {
    super::read(fetch, &format!("{origin}/api/inbox"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Inbox {
    /// Every other thread the owner is subscribed to that holds an unread post, the latest post
    /// first.
    pub unread: Vec<Unread>,
}

/// One unread thread: an entry as a channel's read gives it, with its place and latest post.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Unread {
    pub id: u64,
    pub title: String,
    /// Where the thread is: "#<slug>", a role's name for a Direct thread, or "General".
    #[serde(default)]
    pub place: String,
    #[serde(default)]
    pub root_text: String,
    pub last: Last,
    /// The newest post's id.
    #[serde(default)]
    pub last_id: Option<u64>,
    /// The role, when the thread is that role's standing topic with the owner: its Direct
    /// conversation (app.md, Inbox rows; t-1169).
    #[serde(default)]
    pub direct_role: Option<String>,
    /// In a standing topic, the thread inside the conversation its newest post is in.
    #[serde(default)]
    pub direct_thread: Option<DirectThread>,
}

/// A thread inside a Direct conversation: its top-level message's id and headline.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DirectThread {
    pub id: u64,
    pub title: String,
}

/// How `yardd` opens a standing topic's root post (store/standing.rs): "The standing topic
/// between the owner and <role> (...". The root is never shown (app.md, Inbox rows).
const STANDING_ROOT: &str = "The standing topic between the owner and ";

impl Unread {
    /// The role whose Direct conversation this is: the read's `direct_role`, or for a server
    /// without it, the role `yardd`'s root note names.
    pub fn direct(&self) -> Option<String> {
        if let Some(role) = self.direct_role.as_ref().filter(|r| !r.is_empty()) {
            return Some(role.clone());
        }
        let rest = self.root_text.trim().strip_prefix(STANDING_ROOT)?;
        let role = rest.split([' ', ':', '(']).next().unwrap_or_default();
        (!role.is_empty()).then(|| role.to_owned())
    }
}

/// A thread's latest post: its sender and first line.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Last {
    pub by: String,
    pub line: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn inbox_reads_each_unread_thread_with_its_latest_post() {
        let fake = Fake::console();
        let inbox = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/inbox"]);
        let ids: Vec<u64> = inbox.unread.iter().map(|u| u.id).collect();
        assert_eq!(ids, [50, 30, 10, 80]);
        assert_eq!(inbox.unread[0].place, "#console");
        assert_eq!(inbox.unread[0].last.by, "surveyor");
        assert!(inbox.unread[0].last.line.starts_with("Found it"));
    }

    fn unread(extra: serde_json::Value) -> Unread {
        let mut v =
            serde_json::json!({"id": 1, "title": "T", "last": {"by": "design", "line": "L"}});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_standing_topic_is_known_by_its_role_or_by_yardds_root_note() {
        let marked = unread(serde_json::json!({"direct_role": "design",
            "direct_thread": {"id": 9, "title": "The Inbox row"}, "last_id": 12}));
        assert_eq!(marked.direct().as_deref(), Some("design"));
        assert_eq!(marked.direct_thread.as_ref().map(|t| t.id), Some(9));
        assert_eq!(marked.last_id, Some(12));
        let old = unread(serde_json::json!({"root_text":
            "The standing topic between the owner and design (roles.md section 10): notes."}));
        assert_eq!(old.direct().as_deref(), Some("design"));
        let plain = unread(serde_json::json!({"root_text": "The standing topic is fine."}));
        assert_eq!(plain.direct(), None);
    }

    #[test]
    fn the_consoles_inbox_fixture_reads() {
        let fake = Fake::console();
        fake.serve("/api/inbox", fixture!("inbox.json"));
        let inbox = get(&fake, "https://yard.example.ts.net").unwrap();
        assert!(!inbox.unread.is_empty());
    }

    #[test]
    fn an_answer_with_no_unread_list_is_a_failed_read() {
        let fake = Fake::console();
        fake.serve("/api/inbox", r#"{"needs":[]}"#);
        assert!(get(&fake, "https://yard.example.ts.net").is_err());
    }
}
