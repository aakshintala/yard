//! `GET /api/needs-you`: the threads the owner owes, oldest first by `last_at`; and
//! `POST /api/needs-you/dismiss`, which takes alerts and questions out of it (console-api.md, Needs you, Dismiss).

use serde::Deserialize;

use super::picture::{WriteError, write};
use super::{Fetch, Method, ReadError};

/// `GET <origin>/api/needs-you`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<NeedsYou, ReadError> {
    super::read(fetch, &format!("{origin}/api/needs-you"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NeedsYou {
    pub topics: Vec<Owed>,
    /// The answers roles recorded in the owner's name that wait to be confirmed, the longest
    /// waiting first: each is a confirm card (console-api.md, "Confirm what you said").
    #[serde(default)]
    pub recorded_answers: Vec<super::system::Recorded>,
}

/// One thread the owner owes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Owed {
    /// The thread; none for a park, which opens no thread.
    #[serde(default)]
    pub id: u64,
    pub title: String,
    /// The role whose post the owner owes; none for a park.
    #[serde(default)]
    pub asked_by: String,
    #[serde(default)]
    pub last_at: i64,
    /// A park the owner takes: its ticket, why it stopped and when it parked
    /// (`kind` is `park`). It opens the ticket's page.
    #[serde(default)]
    pub ticket: Option<String>,
    /// The current title of the root's ticket; none without a ticket the console can read.
    #[serde(default)]
    pub ticket_title: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
    /// Its piece of work or stream; none for General.
    #[serde(default)]
    pub work: Option<String>,
    /// Where the thread is, as the thread read's `place`; empty for a park.
    #[serde(default)]
    pub place: String,
    /// `question`, `alert` or `park`: an alert or a question may be dismissed, a park may not.
    #[serde(default)]
    pub kind: String,
    /// The newest post's id; in a standing topic, its newest unread post's.
    #[serde(default)]
    pub last_id: Option<u64>,
    /// Unread by its posts or by the owner's mark.
    #[serde(default)]
    pub unread: bool,
    /// The role, when the thread is that role's standing topic with the owner (t-1169).
    #[serde(default)]
    pub direct_role: Option<String>,
    /// In a standing topic, the thread inside the conversation its newest unread post is in.
    #[serde(default)]
    pub direct_thread: Option<super::inbox::DirectThread>,
}

impl Owed {
    /// The role whose Direct conversation this row is, from the read's `direct_role`.
    pub fn direct(&self) -> Option<&str> {
        self.direct_role.as_deref().filter(|r| !r.is_empty())
    }

    /// Whether the thread is in a Direct conversation: a standing topic, or one with no
    /// channel that `yardd` places with a role rather than in General.
    pub fn in_direct(&self) -> bool {
        self.direct().is_some()
            || (self.work.is_none() && !matches!(self.place.as_str(), "" | "General"))
    }

    pub fn alert(&self) -> bool {
        self.kind == "alert"
    }

    /// A row the owner may dismiss without answering: an alert, or a question, which yardd
    /// resolves with "Dismissed by the owner" and no answer (console-api.md, Dismiss).
    pub fn dismissable(&self) -> bool {
        self.alert() || self.kind == "question"
    }

    /// A park the owner takes, which opens its ticket and no thread.
    pub fn park(&self) -> bool {
        self.kind == "park"
    }
}

/// `POST <origin>/api/needs-you/dismiss` with the alerts and questions `topics` names, a session write. The
/// console's words come back: "Dismissed <n> alerts".
pub fn dismiss(fetch: &dyn Fetch, origin: &str, topics: &[u64]) -> Result<String, WriteError> {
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
