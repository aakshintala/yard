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
        assert_eq!(ids, [50, 30, 10]);
        assert_eq!(inbox.unread[0].place, "#console");
        assert_eq!(inbox.unread[0].last.by, "surveyor");
        assert!(inbox.unread[0].last.line.starts_with("Found it"));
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
