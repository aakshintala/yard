//! `GET /api/tickets/{id}` and `GET /api/tickets/{id}/sessions`: the ticket page
//! (console-api.md, Tickets, "The ticket page"), with `POST /api/tickets/{id}/unpark` and
//! `/park-move`, its two writes.

use serde::Deserialize;
use serde_json::Value;

use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer, ReadError, signed};
use crate::platform::Passkey as Signer;

/// Whether `id` is a ticket id, `t-<digits>` with the number a positive `i64`, as the store
/// numbers them: anything else is never put in a path.
pub(crate) fn is_id(id: &str) -> bool {
    id.strip_prefix("t-").is_some_and(|n| {
        (1..=19).contains(&n.len())
            && n.bytes().all(|b| b.is_ascii_digit())
            && n.parse::<i64>().is_ok()
    })
}

/// Sends an owner's comment to the ticket's repository role; the server creates its thread.
#[cfg(test)]
pub(crate) fn comment(
    fetch: &dyn Fetch,
    origin: &str,
    id: &str,
    text: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(), WriteError> {
    comment_body(fetch, origin, id, text, model, effort, &[], &[], &[])
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn comment_body(
    fetch: &dyn Fetch,
    origin: &str,
    id: &str,
    text: &str,
    model: Option<&str>,
    effort: Option<&str>,
    files: &[u64],
    tags: &[String],
    skills: &[String],
) -> Result<(), WriteError> {
    if !is_id(id) {
        return Err(WriteError::Refused("Not a ticket id".into()));
    }
    let mut body = serde_json::json!({"text": text});
    if !files.is_empty() {
        body["files"] = serde_json::json!(files);
    }
    if !tags.is_empty() {
        body["tags"] = serde_json::json!(tags);
    }
    if !skills.is_empty() {
        body["skills"] = serde_json::json!(skills);
    }
    if let Some(model) = model {
        body["model"] = model.into();
    }
    if let Some(effort) = effort {
        body["effort"] = effort.into();
    }
    super::picture::write(
        fetch,
        Method::Json,
        &format!("{origin}/api/tickets/{id}/comments"),
        body.to_string().as_bytes(),
    )
    .map(|_| ())
}

/// `GET <origin>/api/tickets/<id>`: the ticket, or `None` for an id the console does not hold
/// (404), which the page draws as "No ticket t-<n>".
pub(crate) fn get(fetch: &dyn Fetch, origin: &str, id: &str) -> Result<Option<Detail>, ReadError> {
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

/// `GET <origin>/api/tickets/<id>/sessions`: its runs, newest first. The read wants the owner's
/// session, so it goes with the token (`Fetch::get_session`).
pub(crate) fn sessions(fetch: &dyn Fetch, origin: &str, id: &str) -> Result<Vec<Run>, ReadError> {
    if !is_id(id) {
        return Ok(Vec::new());
    }
    let answer = fetch
        .get_session(&format!("{origin}/api/tickets/{id}/sessions"))
        .map_err(|NoAnswer| ReadError::NoAnswer)?;
    if answer.status != 200 {
        return Err(ReadError::NotYard);
    }
    let read: Sessions = serde_json::from_str(&answer.body).map_err(|_| ReadError::NotYard)?;
    Ok(read.runs)
}

#[derive(Deserialize)]
struct Sessions {
    #[serde(default)]
    runs: Vec<Run>,
}

/// One run of the Sessions card.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Run {
    pub(crate) id: i64,
    #[serde(default)]
    pub(crate) kind: String,
    /// `author` or `review`; null for a run that is not a ticket's job.
    #[serde(default)]
    pub(crate) side: Option<String>,
    #[serde(default)]
    pub(crate) model: Option<String>,
    #[serde(default)]
    pub(crate) started_at: Option<i64>,
    #[serde(default)]
    pub(crate) ended_at: Option<i64>,
    /// The machine it ran on, by the name yard gives it.
    #[serde(default)]
    pub(crate) host: Option<String>,
    /// What its job cost; none until one is recorded. Zero is a cost.
    #[serde(default)]
    pub(crate) cost_usd: Option<f64>,
    /// How its job ended: `done`, `failed` or `stopped`; none while it runs.
    #[serde(default)]
    pub(crate) outcome: Option<String>,
    /// Its selected and actual machines, account and state; nothing recorded for a job reader.
    #[serde(default)]
    pub(crate) machines: super::machines::Machines,
}

/// The ticket's one comment thread, absent on older servers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Comments {
    pub(crate) topic: Option<u64>,
    pub(crate) to: Option<String>,
    #[serde(default)]
    pub(crate) count: usize,
}

/// The fields the page draws. Each is optional or defaulted, so a console older or newer than
/// the app still gives a page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Detail {
    pub(crate) id: String,
    pub(crate) title: String,
    /// Whole Markdown source; absent on servers without ticket editing.
    #[serde(default)]
    pub(crate) body: Option<String>,
    #[serde(default)]
    pub(crate) revision: Option<i64>,
    /// The comment thread, absent when the server predates ticket comments.
    #[serde(default)]
    pub(crate) comments: Option<Comments>,
    /// One plain line on what it changes for the owner; null for a ticket filed before
    /// summaries (t-1180), which shows no summary line.
    #[serde(default)]
    pub(crate) summary: Option<String>,
    /// Whether the owner will notice the change.
    #[serde(default)]
    pub(crate) visible: bool,
    /// `flight`, `parked`, `ready`, `done`, or null for a blocked, unclaimed ticket.
    #[serde(default)]
    pub(crate) group: Option<String>,
    #[serde(default)]
    pub(crate) position: Option<String>,
    #[serde(default)]
    pub(crate) labels: Vec<String>,
    #[serde(default)]
    pub(crate) repo_labels: Vec<String>,
    #[serde(default)]
    pub(crate) repo_milestones: Vec<String>,
    #[serde(default)]
    pub(crate) milestone: Option<Value>,
    #[serde(default)]
    pub(crate) host: Option<String>,
    #[serde(default)]
    pub(crate) pr: Option<u64>,
    #[serde(default)]
    pub(crate) pr_url: Option<String>,
    #[serde(default)]
    pub(crate) issue: Option<u64>,
    #[serde(default)]
    pub(crate) issue_url: Option<String>,
    #[serde(default)]
    pub(crate) problem: Option<String>,
    #[serde(default)]
    pub(crate) after: Option<String>,
    #[serde(default)]
    pub(crate) intro: Option<String>,
    /// The body's other `## ` sections, in its order.
    #[serde(default)]
    pub(crate) sections: Vec<Section>,
    /// Who filed it; null when nobody was recorded.
    #[serde(default)]
    pub(crate) filed_by: Option<String>,
    /// Its own level: `urgent`, `normal` or `low`.
    #[serde(default)]
    pub(crate) priority: Option<String>,
    /// The level it runs at, its own or one it inherits.
    #[serde(default)]
    pub(crate) priority_effective: Option<String>,
    #[serde(default)]
    pub(crate) priority_why: Option<String>,
    /// The ticket whose level it inherits.
    #[serde(default)]
    pub(crate) priority_from: Option<String>,
    #[serde(default)]
    pub(crate) fixes_main: bool,
    #[serde(default)]
    pub(crate) review: Option<Review>,
    #[serde(default)]
    pub(crate) rounds: u32,
    #[serde(default)]
    pub(crate) findings: Vec<Finding>,
    #[serde(default)]
    pub(crate) note: Option<String>,
    #[serde(default)]
    pub(crate) done_when: Vec<String>,
    /// Whether the body has a Done when heading, with a list under it or not.
    #[serde(default)]
    pub(crate) has_done_when: bool,
    #[serde(default)]
    pub(crate) steps: Vec<Step>,
    #[serde(default)]
    pub(crate) park: Option<Park>,
    #[serde(default)]
    pub(crate) question: Option<i64>,
    #[serde(default)]
    pub(crate) decisions: Vec<Decision>,
    #[serde(default)]
    pub(crate) spend: Option<Spend>,
    /// How many of its jobs ran and ended with no session run to list: its checks, and
    /// model jobs from before yard kept sessions.
    #[serde(default)]
    pub(crate) jobs_without_session: u32,
    /// How many of those are checks. None from a service that does not say.
    #[serde(default)]
    pub(crate) checks_without_session: Option<u32>,
    #[serde(default)]
    pub(crate) waiting: Option<Waiting>,
    #[serde(default)]
    pub(crate) threads: Vec<Thread>,
    #[serde(default)]
    pub(crate) phases: Vec<Phase>,
    /// The tickets this one waits on, open first.
    #[serde(default)]
    pub(crate) blocked_by: Vec<Edge>,
    /// The tickets that wait on this one, open first.
    #[serde(default)]
    pub(crate) blocks: Vec<Edge>,
    #[serde(default)]
    pub(crate) closed_at: Option<i64>,
    /// Holds are kept separately: clearing one must not remove the other.
    #[serde(default)]
    pub(crate) merge_hold: Option<Value>,
    #[serde(default)]
    pub(crate) hold: Option<Value>,
    #[serde(default)]
    pub(crate) holds: Vec<Value>,
    #[serde(default)]
    pub(crate) external: Vec<Value>,
    #[serde(default)]
    pub(crate) filed: Option<i64>,
    /// The shelves it is on (console-api.md, `shelves[]`).
    #[serde(default)]
    pub(crate) shelves: Vec<super::shelf::Shelved>,
}

/// A section of the ticket's text under a heading of its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Section {
    pub(crate) title: String,
    pub(crate) text: String,
}

/// Why a ticket is urgent, as its Priority row says it (D-1500-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Urgent {
    /// Its own level, with the recorded reason, if any.
    Own(Option<String>),
    /// Its mark as the fix for main.
    FixesMain,
    /// The ticket that waits for it.
    WaitedOn(String),
    /// The read gives the level and no source.
    Unsaid,
}

impl Detail {
    /// Why it is urgent, when it is: the first that applies of its own level, its fix-for-main
    /// mark and the level it inherits, as the list's "urgent" chip has it.
    pub(crate) fn urgent(&self) -> Option<Urgent> {
        if self.priority_effective.as_deref() != Some("urgent") {
            return None;
        }
        if self.priority.as_deref() == Some("urgent") {
            let why = self
                .priority_why
                .as_deref()
                .map(str::trim)
                .filter(|w| !w.is_empty());
            return Some(Urgent::Own(why.map(str::to_owned)));
        }
        if self.fixes_main {
            return Some(Urgent::FixesMain);
        }
        Some(
            self.priority_from
                .clone()
                .map_or(Urgent::Unsaid, Urgent::WaitedOn),
        )
    }

    /// The milestone's name: the console gives a string, or an object with a `title`.
    pub(crate) fn milestone(&self) -> Option<String> {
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
    pub(crate) fn filed_at(&self) -> Option<i64> {
        self.filed
            .or_else(|| self.phases.first().and_then(|p| p.from))
            .or_else(|| self.steps.iter().find_map(|s| s.at))
    }
}

/// One dependency edge of the Blocks section (D-327-4).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Edge {
    pub(crate) ticket: String,
    #[serde(default)]
    pub(crate) title: String,
    /// The ticket's state word as `tickets[]` gives it; null for a blocked, unclaimed ticket.
    #[serde(default)]
    pub(crate) state: Option<String>,
}

impl Edge {
    /// Whether the ticket is still open: not done.
    pub(crate) fn is_open(&self) -> bool {
        self.state.as_deref() != Some("done")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Review {
    #[serde(default)]
    pub(crate) tier_words: String,
    #[serde(default)]
    pub(crate) reviewers: Vec<String>,
    #[serde(default)]
    pub(crate) round: u32,
    #[serde(default)]
    pub(crate) findings_open: u32,
    #[serde(default)]
    pub(crate) findings_closed: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: i64,
    #[serde(default)]
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) text: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Step {
    #[serde(default)]
    pub(crate) at: Option<i64>,
    pub(crate) text: String,
    /// `done`, `now`, `bad` or `todo`.
    pub(crate) state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Park {
    #[serde(default)]
    pub(crate) step: String,
    #[serde(default)]
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) seen: String,
    /// Who has it, in words: the owner, a role, or a lane agent.
    #[serde(default)]
    pub(crate) who: Option<String>,
    /// The role's shared sweep, absent once the stop starts or no longer waits.
    #[serde(default)]
    pub sweep_wait: Option<SweepWait>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SweepWait {
    pub since: i64,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Decision {
    pub(crate) id: String,
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) decided_by: Option<String>,
    #[serde(default)]
    pub(crate) ratified_by: Option<String>,
    #[serde(default)]
    pub(crate) replaced_by: Option<String>,
    /// When it was given.
    #[serde(default)]
    pub(crate) at: Option<i64>,
    /// The words asked, where yard stored them.
    #[serde(default)]
    pub(crate) asked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Spend {
    #[serde(default)]
    pub(crate) jobs: u32,
    #[serde(default)]
    pub(crate) cost_usd: f64,
    #[serde(default)]
    pub(crate) cost_jobs: u32,
    /// How many jobs ended with no cost given. None from a console older than the field.
    #[serde(default)]
    pub(crate) no_cost_jobs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Waiting {
    #[serde(default)]
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) host: Option<String>,
    #[serde(default)]
    pub(crate) cause: Option<String>,
}

/// A thread about the ticket.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Thread {
    #[serde(default)]
    pub(crate) place: String,
    pub(crate) title: String,
    pub(crate) topic: i64,
}

/// A phase of Activity: Filed, Build, Review round 1, Fix, …, Merged.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Phase {
    pub(crate) name: String,
    /// `done`, `now`, `parked` or `merged`.
    #[serde(default)]
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) from: Option<i64>,
    #[serde(default)]
    pub(crate) to: Option<i64>,
    #[serde(default)]
    pub(crate) outcome: Option<String>,
    #[serde(default)]
    pub(crate) steps: Vec<Entry>,
}

/// A step of a phase: an activity entry (`GET /api/activity`) with `stands_out`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Entry {
    #[serde(default)]
    pub(crate) at: Option<i64>,
    #[serde(default)]
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) text: Option<String>,
    /// A role's post: its action.
    #[serde(default)]
    pub(crate) post: Option<Value>,
    #[serde(default)]
    pub(crate) stands_out: Option<Value>,
    /// A failure's run: the session whose log the step links to.
    #[serde(default)]
    pub(crate) run: Option<i64>,
    /// A review finding's card.
    #[serde(default)]
    pub(crate) finding: Option<Card>,
    /// A role's action: why it acted.
    #[serde(default)]
    pub(crate) reason: Option<String>,
}

/// A review finding as a step shows it: its severity, its file, its text and how it was
/// resolved.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Card {
    #[serde(default)]
    pub(crate) severity: Option<String>,
    #[serde(default)]
    pub(crate) file: Option<String>,
    #[serde(default)]
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) resolution: Option<String>,
}

/// Which of the four steps that stand out a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    Failure,
    Park,
    Finding,
    Action,
}

impl Entry {
    /// What a step that stands out is: a role's action (it has a post), a review finding, a
    /// park, else a failure. `None` for a routine step.
    pub(crate) fn stand(&self) -> Option<Stand> {
        if !self.stands_out() {
            return None;
        }
        let word = match &self.stands_out {
            Some(Value::String(s)) => s.as_str(),
            _ => "",
        };
        Some(if self.post.is_some() || word == "action" {
            Stand::Action
        } else if self.finding.is_some() || word == "finding" || self.kind == "finding" {
            Stand::Finding
        } else if word == "park" || self.kind == "park" {
            Stand::Park
        } else {
            Stand::Failure
        })
    }

    /// Whether it is one of the four steps that stand out: a failure, a park, a finding or a
    /// role's action.
    pub(crate) fn stands_out(&self) -> bool {
        match &self.stands_out {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Null) | None => false,
            Some(_) => true,
        }
    }

    /// Whether the step is running now.
    pub(crate) fn running(&self) -> bool {
        self.kind == "running"
    }

    /// The step's line: the entry's text, else its post's.
    pub(crate) fn line(&self) -> String {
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
    pub(crate) fn starts_open(&self) -> bool {
        matches!(self.state.as_str(), "now" | "parked")
            || self.steps.iter().any(|s| {
                s.running()
                    || matches!(
                        s.stand(),
                        Some(Stand::Failure | Stand::Park | Stand::Finding)
                    )
            })
    }
}

/// What an unpark did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unparked {
    /// The ticket goes on, with the console's words.
    Done(String),
    /// Blockers are still open: the console names them and asks to confirm.
    Confirm(Vec<String>),
}

/// A signed hold or close, preserving the server's confirmation reasons.
pub(crate) fn owner_action(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    id: &str,
    action: &str,
    body: &Value,
) -> Result<Unparked, WriteError> {
    if !is_id(id) || !matches!(action, "hold" | "close") {
        return Err(WriteError::Refused("no such ticket".into()));
    }
    let path = format!("/api/tickets/{id}/{action}");
    let answer = signed::write_answer(fetch, passkey, origin, &path, body.to_string().as_bytes())?;
    if answer.status == 409
        && let Ok(v) = serde_json::from_str::<Value>(&answer.body)
        && v["error"] == "confirm"
    {
        let reasons = match &v["detail"] {
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        };
        return Ok(Unparked::Confirm(reasons));
    }
    read_reply(answer).map(|w| Unparked::Done(w.text))
}

/// `POST <origin>/api/tickets/<id>/unpark`, signed: `{}` or `{"note"}`, with `"confirm": true`
/// once the owner has confirmed past the open blockers. The 409 `confirm` answer consumes the
/// challenge, so the confirmed write asks for a new one.
pub(crate) fn unpark(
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
    let answer = signed::write_answer(fetch, passkey, origin, &path, body.as_bytes())?;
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
pub(crate) fn park_move(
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
        fake.set_token(ORIGIN, Some("tok".into()));
        for (id, _, _) in DETAILS {
            let t = get(&fake, ORIGIN, id).unwrap().expect(id);
            assert_eq!(t.id, *id);
            sessions(&fake, ORIGIN, id).unwrap();
        }
        let t = get(&fake, ORIGIN, "t-49").unwrap().unwrap();
        assert_eq!(t.question, Some(2));
        // A park opens no thread (console-api.md, What `yardd` posts).
        assert!(t.threads.is_empty());
        assert_eq!(sessions(&fake, ORIGIN, "t-49").unwrap().len(), 2);
    }

    /// `tickets/t-53.json` has no sessions fixture, so `DETAILS` cannot hold it.
    #[test]
    fn a_ticket_fixture_without_sessions_reads() {
        let fake = Fake::console();
        fake.serve("/api/tickets/t-53", fixture!("tickets/t-53.json"));
        assert_eq!(
            get(&fake, ORIGIN, "t-53").unwrap().expect("t-53").id,
            "t-53"
        );
    }

    #[test]
    fn comments_write_the_ticket_endpoint_and_return_the_consoles_refusal() {
        let fake = Fake::console();
        comment(&fake, ORIGIN, "t-1", "Hello", None, None).unwrap();
        assert_eq!(fake.written()[0].1, "https://y/api/tickets/t-1/comments");
        assert_eq!(fake.written()[0].2, br#"{"text":"Hello"}"#);
        comment_body(
            &fake,
            ORIGIN,
            "t-1",
            "Picked",
            Some("sonnet"),
            Some("high"),
            &[17],
            &["chief".into()],
            &["diagnose".into()],
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fake.written()[1].2).unwrap(),
            serde_json::json!({"text": "Picked", "model": "sonnet", "effort": "high", "files":[17], "tags":["chief"], "skills":["diagnose"]})
        );
        fake.answer_each(
            "/api/tickets/t-1/comments",
            &[(409, r#"{"ok":false,"error":"No role"}"#)],
        );
        assert_eq!(
            comment(&fake, ORIGIN, "t-1", "Keep me", None, None),
            Err(WriteError::Refused("No role".into()))
        );
        assert!(comment(&fake, ORIGIN, "../x", "Hello", None, None).is_err());
        assert_eq!(fake.written().len(), 3);
    }

    #[test]
    fn ticket_comments_read_with_or_without_the_optional_field() {
        let fake = Fake::console();
        fake.serve("/api/tickets/t-1", r#"{"id":"t-1","title":"Old server"}"#);
        assert_eq!(get(&fake, ORIGIN, "t-1").unwrap().unwrap().comments, None);
        fake.serve(
            "/api/tickets/t-1",
            r#"{"id":"t-1","title":"Comments","comments":{"topic":17,"to":"chief","count":21}}"#,
        );
        let comments = get(&fake, ORIGIN, "t-1")
            .unwrap()
            .unwrap()
            .comments
            .unwrap();
        assert_eq!(
            (comments.topic, comments.to.as_deref(), comments.count),
            (Some(17), Some("chief"), 21)
        );
        fake.serve(
            "/api/tickets/t-1",
            r#"{"id":"t-1","title":"No role","comments":{"topic":null,"to":null,"count":0}}"#,
        );
        let comments = get(&fake, ORIGIN, "t-1")
            .unwrap()
            .unwrap()
            .comments
            .unwrap();
        assert_eq!(
            (comments.topic, comments.to, comments.count),
            (None, None, 0)
        );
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
    fn the_sessions_read_needs_the_owners_token_and_a_run_with_side_null_reads() {
        let fake = Fake::console();
        assert_eq!(sessions(&fake, ORIGIN, "t-49"), Err(ReadError::NotYard));
        fake.set_token(ORIGIN, Some("tok".into()));
        assert_eq!(sessions(&fake, ORIGIN, "t-49").unwrap().len(), 2);
        fake.serve(
            "/api/tickets/t-49/sessions",
            r#"{"ticket":"t-49","runs":[{"id":7,"kind":"job","side":null,"model":null,"started_at":1,"ended_at":null,"events":0}]}"#,
        );
        let runs = sessions(&fake, ORIGIN, "t-49").unwrap();
        assert_eq!((runs.len(), runs[0].side.clone()), (1, None));
    }

    #[test]
    fn an_id_is_any_positive_i64_and_nothing_else() {
        for ok in ["t-1", "t-1000000000000", "t-9223372036854775807"] {
            assert!(is_id(ok), "{ok}");
        }
        for bad in [
            "t-",
            "t-9223372036854775808",
            "t-10000000000000000000",
            "t-1x",
            "t--1",
            "T-1",
            "t-+1",
        ] {
            assert!(!is_id(bad), "{bad}");
        }
    }

    #[test]
    fn a_finding_is_not_a_failure_and_each_step_that_stands_out_is_told_apart() {
        let phase = |steps: Value| -> Phase {
            serde_json::from_value(
                serde_json::json!({"name": "Review", "state": "done", "steps": steps}),
            )
            .unwrap()
        };
        let p = phase(serde_json::json!([
            {"kind": "failure", "stands_out": true, "run": 4},
            {"kind": "finding", "stands_out": "finding", "finding": {"severity": "P1", "file": "a.rs", "text": "x", "resolution": "fixed"}},
            {"kind": "park", "stands_out": true},
            {"kind": "decision", "stands_out": true, "post": {"text": "ok"}},
            {"kind": "step"}
        ]));
        let kinds: Vec<_> = p.steps.iter().map(Entry::stand).collect();
        assert_eq!(
            kinds,
            [
                Some(Stand::Failure),
                Some(Stand::Finding),
                Some(Stand::Park),
                Some(Stand::Action),
                None
            ]
        );
        assert_eq!(p.steps[0].run, Some(4));
        assert_eq!(
            p.steps[1].finding.as_ref().unwrap().file.as_deref(),
            Some("a.rs")
        );
        assert!(p.starts_open());
        // A phase whose only standout is a finding is open, and has no failure to count.
        let only = phase(
            serde_json::json!([{"kind": "finding", "stands_out": true, "finding": {"text": "x"}}]),
        );
        assert!(only.starts_open());
    }

    #[test]
    fn a_ticket_waiting_on_two_tickets_lists_them_open_first() {
        let fake = Fake::console();
        let t = get(&fake, ORIGIN, "t-51").unwrap().unwrap();
        assert_eq!(t.group, None);
        let waits: Vec<_> = t
            .blocked_by
            .iter()
            .map(|e| (e.ticket.as_str(), e.is_open()))
            .collect();
        assert_eq!(waits, [("t-50", true), ("t-39", false)]);
        let t = get(&fake, ORIGIN, "t-39").unwrap().unwrap();
        assert_eq!(
            t.blocks
                .iter()
                .map(|e| e.ticket.as_str())
                .collect::<Vec<_>>(),
            ["t-51"]
        );
        assert!(
            get(&fake, ORIGIN, "t-38")
                .unwrap()
                .unwrap()
                .blocked_by
                .is_empty()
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
