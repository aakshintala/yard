//! `GET /api/inbox`: the unread and Needs you lists (console-api.md, Read endpoints,
//! `GET /api/inbox`). The app reads its `unread` list; Needs you still comes from `GET /api/needs-you`.
//! The server read is t-485's; until it lands a console answers 404 and Unread reads as unknown.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/inbox`.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Inbox, ReadError> {
    let mut inbox: Inbox = super::read(fetch, &format!("{origin}/api/inbox"))?;
    for u in &mut inbox.unread {
        u.mark = inbox.mark;
    }
    Ok(inbox)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Inbox {
    /// Every other thread the owner is subscribed to that holds an unread post, the latest post
    /// first.
    pub(crate) unread: Vec<Unread>,
    /// Every thread that needs the owner, read or not ([`Unread::read`]), in needs-you order.
    /// Parks do not appear here.
    #[serde(default, deserialize_with = "needs_threads")]
    pub(crate) needs: Vec<Unread>,
    /// The number of the newest unread mark this read saw, which Mark all read sends.
    #[serde(default)]
    pub(crate) mark: u64,
}

/// Needs-you entries use the topic summary's string `last`, unlike unread rows. A thread comes
/// once however many of its questions wait, under its own title.
fn needs_threads<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Unread>, D::Error> {
    let entries = Vec::<serde_json::Value>::deserialize(d)?;
    let mut seen = std::collections::HashSet::new();
    Ok(entries
        .into_iter()
        .filter_map(|mut entry| {
            if entry.get("kind").and_then(|v| v.as_str()) == Some("park") {
                return None;
            }
            let flag = |name: &str| entry.get(name).and_then(|v| v.as_bool()) == Some(true);
            let read = !(flag("unread") || flag("marked"));
            let last = entry.get("last")?.as_str()?.to_owned();
            let by = entry
                .get("last_from")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            entry["last"] = serde_json::json!({"by": by, "line": last});
            if let Some(title) = entry.get("thread_title").filter(|t| t.is_string()) {
                entry["title"] = title.clone();
            }
            let mut thread: Unread = serde_json::from_value(entry).ok()?;
            thread.read = read;
            seen.insert(thread.id).then_some(thread)
        })
        .collect())
}

/// One unread thread: an entry as a channel's read gives it, with its place and latest post.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Unread {
    pub(crate) id: u64,
    pub(crate) title: String,
    /// [`Inbox::mark`] of the read that held this row ([`get`]).
    #[serde(skip)]
    pub(crate) mark: u64,
    /// A Needs-you entry with no unread post and no unread mark ([`Inbox::needs`]).
    #[serde(skip)]
    pub(crate) read: bool,
    /// Where the thread is: "#<slug>", "Direct" for a standing topic, "Direct · <role>" for a
    /// thread inside one, a role's name for another Direct thread, or "General".
    #[serde(default)]
    pub(crate) place: String,
    #[serde(default)]
    pub(crate) root_text: String,
    /// Time of the newest post, in milliseconds.
    #[serde(default)]
    pub(crate) last_at: i64,
    pub(crate) last: Last,
    /// Jobs started by this thread, and pick-ups (not drawn as activity).
    #[serde(default)]
    pub(crate) activity: Vec<super::thread::Activity>,
    /// Where each role taking part is to run and runs, for this thread.
    #[serde(default)]
    pub(crate) role_machines: Vec<super::machines::InThread>,
    /// The newest post's id.
    #[serde(default)]
    pub(crate) last_id: Option<u64>,
    /// The role, when the thread is that role's standing topic with the owner: its Direct
    /// conversation (app.md, Recent rows; t-1169).
    #[serde(default)]
    pub(crate) direct_role: Option<String>,
    /// In a standing topic, the thread inside the conversation its newest post is in.
    #[serde(default)]
    pub(crate) direct_thread: Option<DirectThread>,
    /// The ticket its root is about.
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    /// The current title of the root's ticket; none without a ticket the console can read.
    #[serde(default)]
    pub(crate) ticket_title: Option<String>,
}

/// A thread inside a Direct conversation: its top-level message's id and headline.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct DirectThread {
    pub(crate) id: u64,
    pub(crate) title: String,
}

impl Unread {
    /// The role whose Direct conversation this is: the read's `direct_role`. `yardd` names a
    /// standing topic by its role and places it "Direct" (t-1257); the app never reads its root.
    pub(crate) fn direct(&self) -> Option<String> {
        self.direct_role.clone().filter(|r| !r.is_empty())
    }
}

/// A thread's latest post: its sender and first line.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Last {
    pub(crate) by: String,
    pub(crate) line: String,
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
    fn a_standing_topic_is_known_by_its_role_alone() {
        let marked = unread(serde_json::json!({"direct_role": "design",
            "direct_thread": {"id": 9, "title": "The Inbox row"}, "last_id": 12}));
        assert_eq!(marked.direct().as_deref(), Some("design"));
        assert_eq!(marked.direct_thread.as_ref().map(|t| t.id), Some(9));
        assert_eq!(marked.last_id, Some(12));
        // The root's words never make a thread Direct (t-1257).
        let note = unread(serde_json::json!({"root_text":
            "The standing topic between the owner and design (roles.md section 10): notes."}));
        assert_eq!(note.direct(), None);
        let empty = unread(serde_json::json!({"direct_role": ""}));
        assert_eq!(empty.direct(), None);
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
