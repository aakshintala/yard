//! `GET /api/needs-you`: what the owner owes, oldest first by its thread's `last_at`; and
//! `POST /api/needs-you/dismiss`, which takes alerts and questions out of it (console-api.md, Needs you, Dismiss).

use serde::Deserialize;

use super::picture::{WriteError, write};
use super::{Fetch, Method, ReadError};

/// `GET <origin>/api/needs-you`.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<NeedsYou, ReadError> {
    super::read(fetch, &format!("{origin}/api/needs-you"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct NeedsYou {
    pub(crate) topics: Vec<Owed>,
    /// The answers roles recorded in the owner's name that wait to be confirmed, the longest
    /// waiting first: each is a confirm card (console-api.md, "Confirm what you said").
    #[serde(default)]
    pub(crate) recorded_answers: Vec<super::system::Recorded>,
}

/// One thing the owner owes: a thread by its root, one question inside a thread, or a park. A
/// thread may hold several.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Owed {
    /// The thread; none for a park, which opens no thread.
    #[serde(default)]
    pub(crate) id: u64,
    /// The question, when it is one inside the thread rather than its root.
    #[serde(default)]
    pub(crate) question: Option<u64>,
    /// The thread's own title, beside `question`; `title` is then the question's.
    #[serde(default)]
    pub(crate) thread_title: Option<String>,
    pub(crate) title: String,
    /// The role whose post the owner owes; none for a park.
    #[serde(default)]
    pub(crate) asked_by: String,
    #[serde(default)]
    pub(crate) last_at: i64,
    /// A park the owner takes: its ticket, why it stopped and when it parked
    /// (`kind` is `park`). It opens the ticket's page.
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    /// The current title of the root's ticket; none without a ticket the console can read.
    #[serde(default)]
    pub(crate) ticket_title: Option<String>,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) since: Option<i64>,
    /// Its piece of work or stream; none for General.
    #[serde(default)]
    pub(crate) work: Option<String>,
    /// Where the thread is, as the thread read's `place`; empty for a park.
    #[serde(default)]
    pub(crate) place: String,
    /// `question`, `reply_question` (one inside the thread), `alert` or `park`: an alert or a
    /// question may be dismissed, a park may not.
    #[serde(default)]
    pub(crate) kind: String,
    /// The newest post's first line.
    #[serde(default)]
    pub(crate) last: String,
    #[serde(default)]
    pub(crate) activity: Vec<super::thread::Activity>,
    /// Where each role taking part is to run and runs, for this thread.
    #[serde(default)]
    pub(crate) role_machines: Vec<super::machines::InThread>,
    /// The newest post's sender, empty with an older server.
    #[serde(default)]
    pub(crate) last_from: String,
    /// The newest post's id; in a standing topic, its newest unread post's.
    #[serde(default)]
    pub(crate) last_id: Option<u64>,
    /// Unread by its posts or by the owner's mark.
    #[serde(default)]
    pub(crate) unread: bool,
    /// The role, when the thread is that role's standing topic with the owner (t-1169).
    #[serde(default)]
    pub(crate) direct_role: Option<String>,
    /// In a standing topic, the thread inside the conversation its newest unread post is in.
    #[serde(default)]
    pub(crate) direct_thread: Option<super::inbox::DirectThread>,
}

impl Owed {
    /// What tells this entry from every other, and what a dismiss names: the question inside the
    /// thread, else the thread.
    pub(crate) fn item(&self) -> u64 {
        self.question.unwrap_or(self.id)
    }

    /// The title of the thread it opens.
    pub(crate) fn thread_name(&self) -> &str {
        self.thread_title.as_deref().unwrap_or(&self.title)
    }

    /// This thread as Recent's row draws it when neither Inbox nor Recent holds it. An older
    /// server leaves the writer unknown and the unread dot absent.
    pub(crate) fn thread(&self) -> super::inbox::Unread {
        super::inbox::Unread {
            id: self.id,
            title: self.thread_name().to_owned(),
            mark: 0,
            read: !self.unread,
            place: self.place.clone(),
            root_text: String::new(),
            last_at: self.last_at,
            activity: self.activity.clone(),
            role_machines: self.role_machines.clone(),
            last: super::inbox::Last {
                by: self.last_from.clone(),
                line: self.last.clone(),
            },
            last_id: self.last_id,
            direct_role: self.direct_role.clone(),
            direct_thread: self.direct_thread.clone(),
            ticket: self.ticket.clone(),
            ticket_title: self.ticket_title.clone(),
        }
    }

    /// The role whose Direct conversation this row is, from the read's `direct_role`.
    pub(crate) fn direct(&self) -> Option<&str> {
        self.direct_role.as_deref().filter(|r| !r.is_empty())
    }

    /// Whether the thread is in a Direct conversation: a standing topic, or one with no
    /// channel that `yardd` places with a role rather than in General.
    pub(crate) fn in_direct(&self) -> bool {
        self.direct().is_some()
            || (self.work.is_none() && !matches!(self.place.as_str(), "" | "General"))
    }

    pub(crate) fn alert(&self) -> bool {
        self.kind == "alert"
    }

    /// A row the owner may dismiss without answering: an alert, or a question, which yardd
    /// settles as dismissed with no answer (console-api.md, Dismiss).
    pub(crate) fn dismissable(&self) -> bool {
        self.alert() || self.question.is_some() || self.kind == "question"
    }

    /// A park the owner takes, which opens its ticket and no thread.
    pub(crate) fn park(&self) -> bool {
        self.kind == "park"
    }
}

/// `POST <origin>/api/needs-you/dismiss` with the alerts and questions `topics` names, a session write. The
/// console's words come back: "Dismissed <n> alerts".
pub(crate) fn dismiss(
    fetch: &dyn Fetch,
    origin: &str,
    topics: &[u64],
) -> Result<String, WriteError> {
    let body = serde_json::json!({ "topics": topics });
    let url = format!("{origin}/api/needs-you/dismiss");
    write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|w| w.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn needs_you_reads_the_fixture() {
        let fake = Fake::console();
        let n = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/needs-you"]);
        assert_eq!(n.topics.len(), 3);
        assert_eq!(n.topics[0].id, 2);
        assert_eq!(n.topics[0].asked_by, "switchyard");
        assert_eq!(n.topics[0].work, None);
        let alerts: Vec<u64> = n
            .topics
            .iter()
            .filter(|t| t.alert())
            .map(|t| t.id)
            .collect();
        assert_eq!(alerts, [215]);
    }

    #[test]
    fn a_park_the_owner_takes_reads_beside_the_threads() {
        let mut body: serde_json::Value =
            serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
        body["topics"].as_array_mut().unwrap().insert(
            0,
            serde_json::json!({"kind": "park", "ticket": "t-49", "title": "A parked ticket",
                "reason": "ci_failed", "since": 1700}),
        );
        let n: NeedsYou = serde_json::from_value(body).unwrap();
        assert_eq!(n.topics.len(), 4);
        let park = &n.topics[0];
        assert!(park.park() && !park.alert());
        assert_eq!(park.ticket.as_deref(), Some("t-49"));
        assert_eq!(park.since, Some(1700));
        assert_eq!(n.topics[1].id, 2);
    }

    #[test]
    fn a_question_inside_a_thread_is_an_item_of_its_own() {
        let mut body: serde_json::Value =
            serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
        let mut inside = body["topics"][0].clone();
        inside["question"] = 31.into();
        inside["thread_title"] = "The thread".into();
        inside["title"] = "Which one?".into();
        inside["kind"] = "reply_question".into();
        body["topics"].as_array_mut().unwrap().insert(1, inside);
        let n: NeedsYou = serde_json::from_value(body).unwrap();
        let [root, inside] = &n.topics[..2] else {
            unreachable!()
        };
        assert_eq!((root.id, root.item()), (2, 2));
        assert_eq!((inside.id, inside.item()), (2, 31));
        assert_eq!(inside.title, "Which one?");
        assert_eq!(inside.thread_name(), "The thread");
        assert!(inside.dismissable());
    }

    #[test]
    fn dismiss_names_the_alerts_in_one_write() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Dismissed 2 alerts","dismissed":2}"#,
        );
        let said = dismiss(&fake, "https://yard.example.ts.net", &[215, 60]).unwrap();
        let (_, url, body) = fake.written().pop().unwrap();
        assert_eq!(url, "https://yard.example.ts.net/api/needs-you/dismiss");
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body, serde_json::json!({ "topics": [215, 60] }));
        assert_eq!(said, "Dismissed 2 alerts");
    }
}
