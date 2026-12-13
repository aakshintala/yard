//! `GET /api/tickets/{id}` and `GET /api/tickets/{id}/sessions`: the ticket page
//! (console-api.md, Tickets, "The ticket page"), with `POST /api/tickets/{id}/unpark` and
//! `/park-move`, its two writes.

use serde::Deserialize;
use serde_json::Value;

use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer, ReadError, auth, signed};
use crate::platform::Passkey as Signer;

/// Whether `id` is a ticket id, `t-<digits>`: anything else is never put in a path.
pub fn is_id(id: &str) -> bool {
    id.strip_prefix("t-")
        .is_some_and(|n| (1..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `GET <origin>/api/tickets/<id>`: the ticket, or `None` for an id the console does not hold
/// (404), which the page draws as "No ticket t-<n>".
pub fn get(fetch: &dyn Fetch, origin: &str, id: &str) -> Result<Option<Detail>, ReadError> {
    if !is_id(id) {
        return Ok(None);
    }
    let answer = fetch
        .get(&format!("{origin}/api/tickets/{id}"))
        .map_err(|NoAnswer| ReadError::NoAnswer)?;
    match answer.status {
        404 => Ok(None),
        200 => serde_json::from_str(&answer.body)
            .map(Some)
            .map_err(|_| ReadError::NotYard),
        _ => Err(ReadError::NotYard),
    }
}

/// `GET <origin>/api/tickets/<id>/sessions`: its runs, newest first.
pub fn sessions(fetch: &dyn Fetch, origin: &str, id: &str) -> Result<Vec<Run>, ReadError> {
    if !is_id(id) {
        return Ok(Vec::new());
    }
    let read: Sessions = super::read(fetch, &format!("{origin}/api/tickets/{id}/sessions"))?;
    Ok(read.runs)
}

#[derive(Deserialize)]
struct Sessions {
    #[serde(default)]
    runs: Vec<Run>,
}

/// One run of the Sessions card.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Run {
    pub id: i64,
    #[serde(default)]
    pub kind: String,
    /// `author` or `review`.
    #[serde(default)]
    pub side: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub events: u64,
}

/// The fields the page draws. Each is optional or defaulted, so a console older or newer than
/// the app still gives a page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Detail {
    pub id: String,
    pub title: String,
    /// `flight`, `parked`, `ready`, `done`, or null for a blocked, unclaimed ticket.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub position: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub milestone: Option<Value>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub pr: Option<u64>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub issue: Option<u64>,
    #[serde(default)]
    pub issue_url: Option<String>,
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub intro: Option<String>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default)]
    pub rounds: u32,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub done_when: Vec<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub park: Option<Park>,
    #[serde(default)]
    pub question: Option<i64>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub spend: Option<Spend>,
    #[serde(default)]
    pub waiting: Option<Waiting>,
    #[serde(default)]
    pub threads: Vec<Thread>,
    #[serde(default)]
    pub phases: Vec<Phase>,
    #[serde(default)]
    pub closed_at: Option<i64>,
    #[serde(default)]
    pub filed: Option<i64>,
}

impl Detail {
    /// The milestone's name: the console gives a string, or an object with a `title`.
    pub fn milestone(&self) -> Option<String> {
        match self.milestone.as_ref()? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Object(o) => o
                .get("title")
                .or_else(|| o.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => None,
        }
    }

    /// When it was filed: the field, else the first phase or step that has a time.
    pub fn filed_at(&self) -> Option<i64> {
        self.filed
            .or_else(|| self.phases.first().and_then(|p| p.from))
            .or_else(|| self.steps.iter().find_map(|s| s.at))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Review {
    #[serde(default)]
    pub tier_words: String,
    #[serde(default)]
    pub reviewers: Vec<String>,
    #[serde(default)]
    pub round: u32,
    #[serde(default)]
    pub findings_open: u32,
    #[serde(default)]
    pub findings_closed: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Finding {
    pub id: i64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Step {
    #[serde(default)]
    pub at: Option<i64>,
    pub text: String,
    /// `done`, `now`, `bad` or `todo`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Park {
    #[serde(default)]
    pub step: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub seen: String,
    /// Who has it, in words: the owner, a role, or a lane agent.
    #[serde(default)]
    pub who: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Decision {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub ratified_by: Option<String>,
    #[serde(default)]
    pub replaced_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Spend {
    #[serde(default)]
    pub jobs: u32,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub cost_jobs: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Waiting {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub cause: Option<String>,
}

/// A thread about the ticket.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Thread {
    #[serde(default)]
    pub place: String,
    pub title: String,
    pub topic: i64,
}

/// A phase of Activity: Filed, Build, Review round 1, Fix, …, Merged.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Phase {
    pub name: String,
    /// `done`, `now`, `parked` or `merged`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub from: Option<i64>,
    #[serde(default)]
    pub to: Option<i64>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub steps: Vec<Entry>,
}

/// A step of a phase: an activity entry (`GET /api/activity`) with `stands_out`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub at: Option<i64>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: Option<String>,
    /// A role's post: its action.
    #[serde(default)]
    pub post: Option<Value>,
    #[serde(default)]
    pub stands_out: Option<Value>,
}

impl Entry {
    /// Whether it is one of the four steps that stand out: a failure, a park, a finding or a
    /// role's action.
    pub fn stands_out(&self) -> bool {
        match &self.stands_out {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Null) | None => false,
            Some(_) => true,
        }
    }

    /// Whether the step is a role's action, drawn with the role's mark.
    pub fn is_action(&self) -> bool {
        self.post.is_some()
    }

    /// Whether the step is running now.
    pub fn running(&self) -> bool {
        self.kind == "running"
    }

    /// The step's line: the entry's text, else its post's.
    pub fn line(&self) -> String {
        self.text
            .clone()
            .or_else(|| {
                let post = self.post.as_ref()?;
                post.get("text")
                    .or_else(|| post.get("body"))
                    .and_then(Value::as_str)
                    .map(|s| s.lines().next().unwrap_or_default().to_owned())
            })
            .unwrap_or_default()
    }
}

impl Phase {
    /// A phase starts open when it is current, or holds a failure, a finding, a park or a
    /// running step. A role's action stands out but does not open its phase.
    pub fn starts_open(&self) -> bool {
        matches!(self.state.as_str(), "now" | "parked")
            || self
                .steps
                .iter()
                .any(|s| s.running() || (s.stands_out() && !s.is_action()))
    }

    /// Whether a step of it is a failure.
    pub fn failures(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| s.stands_out() && !s.is_action() && s.kind != "park")
            .count()
    }
}

/// What an unpark did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unparked {
    /// The ticket goes on, with the console's words.
    Done(String),
    /// Blockers are still open: the console names them and asks to confirm.
    Confirm(Vec<String>),
}

/// `POST <origin>/api/tickets/<id>/unpark`, signed: `{}` or `{"note"}`, with `"confirm": true`
/// once the owner has confirmed past the open blockers. The 409 `confirm` answer consumes the
/// challenge, so the confirmed write asks for a new one.
pub fn unpark(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    id: &str,
    note: &str,
    confirm: bool,
) -> Result<Unparked, WriteError> {
    if !is_id(id) {
        return Err(WriteError::Refused("no such ticket".into()));
    }
    let mut body = serde_json::Map::new();
    if !note.trim().is_empty() {
        body.insert("note".into(), note.trim().into());
    }
    if confirm {
        body.insert("confirm".into(), true.into());
    }
    let body = Value::Object(body).to_string();
    let path = format!("/api/tickets/{id}/unpark");
    let (name, value) = auth::one_use(fetch, passkey, origin, &path, &body)?;
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            body.as_bytes(),
            &[(name, &value)],
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if answer.status == 409
        && let Ok(v) = serde_json::from_str::<Value>(&answer.body)
        && v["error"] == "confirm"
    {
        let reasons = match &v["detail"] {
            Value::Array(a) => a
                .iter()
                .filter_map(|r| r.as_str().map(str::to_owned))
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        };
        return Ok(Unparked::Confirm(reasons));
    }
    read_reply(answer).map(|w| Unparked::Done(w.text))
}

/// `POST <origin>/api/tickets/<id>/park-move`, signed: hand the park to role `to`, with `why`.
pub fn park_move(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    id: &str,
    to: &str,
    why: &str,
) -> Result<String, WriteError> {
    if !is_id(id) {
        return Err(WriteError::Refused("no such ticket".into()));
    }
    let body = serde_json::json!({ "to": to, "why": why.trim() }).to_string();
    signed::write(
        fetch,
        passkey,
        origin,
        &format!("/api/tickets/{id}/park-move"),
        body.as_bytes(),
    )
    .map(|w| w.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::tickets::DETAILS;
    use crate::fixtures::{Fake, Passkeys};

    const ORIGIN: &str = "https://y";

    #[test]
    fn every_ticket_fixture_and_its_sessions_read() {
        let fake = Fake::console();
        for (id, _, _) in DETAILS {
            let t = get(&fake, ORIGIN, id).unwrap().expect(id);
            assert_eq!(t.id, *id);
            sessions(&fake, ORIGIN, id).unwrap();
        }
        let t = get(&fake, ORIGIN, "t-49").unwrap().unwrap();
        assert_eq!(t.question, Some(2));
        assert_eq!(t.threads[0].topic, 1);
        assert_eq!(sessions(&fake, ORIGIN, "t-49").unwrap().len(), 2);
    }

    #[test]
    fn an_id_the_console_does_not_hold_is_none_and_one_that_is_not_an_id_is_never_asked() {
        let fake = Fake::console();
        assert_eq!(get(&fake, ORIGIN, "t-9999").unwrap(), None);
        assert_eq!(get(&fake, ORIGIN, "../x").unwrap(), None);
        assert_eq!(fake.asked(), ["https://y/api/tickets/t-9999"]);
        let silent = Fake::silent();
        assert_eq!(get(&silent, ORIGIN, "t-1"), Err(ReadError::NoAnswer));
    }

    #[test]
    fn a_phase_starts_open_when_current_or_holding_a_failure_a_finding_a_park_or_a_running_step() {
        let phase = |state: &str, steps: Value| -> Phase {
            serde_json::from_value(
                serde_json::json!({"name": "Build", "state": state, "steps": steps}),
            )
            .unwrap()
        };
        assert!(phase("now", serde_json::json!([])).starts_open());
        assert!(phase("parked", serde_json::json!([])).starts_open());
        assert!(!phase("done", serde_json::json!([{"kind": "merge", "text": "x"}])).starts_open());
        assert!(
            phase(
                "done",
                serde_json::json!([{"kind": "alert", "stands_out": true}])
            )
            .starts_open()
        );
        assert!(phase("done", serde_json::json!([{"kind": "running"}])).starts_open());
        // A role's action stands out but does not open its phase.
        assert!(
            !phase(
                "done",
                serde_json::json!([{"kind": "decision", "stands_out": true, "post": {"text": "ok"}}])
            )
            .starts_open()
        );
    }

    #[test]
    fn unpark_sends_the_note_signed_and_a_confirm_answer_lists_the_open_blockers() {
        let fake = Fake::console();
        fake.answer_each(
            "/api/tickets/t-38/unpark",
            &[
                (
                    409,
                    r#"{"ok":false,"error":"confirm","detail":["t-12 is open"]}"#,
                ),
                (200, r#"{"ok":true,"text":"t-38 goes on"}"#),
            ],
        );
        let passkey = Passkeys::signing();
        assert_eq!(
            unpark(&fake, &passkey, ORIGIN, "t-38", " look again ", false),
            Ok(Unparked::Confirm(vec!["t-12 is open".into()]))
        );
        assert_eq!(
            unpark(&fake, &passkey, ORIGIN, "t-38", "look again", true),
            Ok(Unparked::Done("t-38 goes on".into()))
        );
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/tickets/t-38/unpark");
        assert_eq!(written[0].2, br#"{"note":"look again"}"#);
        assert_eq!(written[1].2, br#"{"confirm":true,"note":"look again"}"#);
        // The 409 consumed the first challenge: the confirmed write took a new one.
        assert_eq!(fake.challenges().len(), 2);
        assert_eq!(fake.headers().len(), 2);
    }

    #[test]
    fn unpark_with_no_note_sends_an_empty_body_and_a_refusal_is_its_reason() {
        let fake = Fake::console();
        fake.answer_each(
            "/api/tickets/t-38/unpark",
            &[(409, r#"{"ok":false,"error":"t-38 is not parked"}"#)],
        );
        assert_eq!(
            unpark(&fake, &Passkeys::signing(), ORIGIN, "t-38", "  ", false),
            Err(WriteError::Refused("t-38 is not parked".into()))
        );
        assert_eq!(fake.written()[0].2, b"{}");
        assert!(unpark(&fake, &Passkeys::signing(), ORIGIN, "x/y", "", false).is_err());
        assert_eq!(fake.written().len(), 1);
    }

    #[test]
    fn park_move_sends_the_role_and_the_why_signed() {
        let fake = Fake::console();
        park_move(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            "t-38",
            "surveyor",
            " yours ",
        )
        .unwrap();
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/tickets/t-38/park-move");
        assert_eq!(written[0].2, br#"{"to":"surveyor","why":"yours"}"#);
        assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
    }
}
