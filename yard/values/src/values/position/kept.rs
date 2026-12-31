//! A ticket's folded state as rows a store can keep, and the step that brings
//! those rows forward by one event.
//!
//! The state is one scalar value and, for each collection that grows with the
//! ticket, one row per member. [`advance`] loads only the members an event can
//! touch ([`loads`]), runs the ordinary [`EventState::advance`] on them and
//! writes back what changed, so its cost does not follow the length of the
//! history. It holds no event interpretation of its own. Edit it when a field
//! is added to [`Facts`] or an event starts to touch another collection; the
//! test build checks every prefix of every fold against it.
//!
//! No SQL is here: a store implements [`Rows`].

use serde_json::{Map, Value, json};

use super::EventState;
use crate::values::event::Event;
use crate::values::ids::{CommitSha, FindingId};
use crate::values::pipeline::FIX_CI_NODE;
use crate::values::step::ParkReason;

/// The version of the kept state. Raise it in any change that makes the fold
/// give another value for a history it could already read, or that changes the
/// shape of [`Facts`] or a member's key: `yardd`
/// then fills every ticket again at its start.
pub const VERSION: i64 = 3;

/// One member of a collection. `ordinal` gives the order; `key` is what an
/// event can find it by, and is not unique in every collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub ordinal: i64,
    pub key: String,
    pub value: Value,
}

/// The kept members of one ticket.
pub trait Rows {
    type Error;
    /// Every member, in order.
    fn all(&self, collection: &str) -> Result<Vec<Row>, Self::Error>;
    /// The members under any of `keys`, in order.
    fn keyed(&self, collection: &str, keys: &[String]) -> Result<Vec<Row>, Self::Error>;
    /// The last member.
    fn tail(&self, collection: &str) -> Result<Option<Row>, Self::Error>;
    /// Insert the member at its ordinal, or replace the one there.
    fn put(&mut self, collection: &str, row: &Row) -> Result<(), Self::Error>;
    fn remove(&mut self, collection: &str, ordinal: i64) -> Result<(), Self::Error>;
    fn clear(&mut self, collection: &str) -> Result<(), Self::Error>;
}

/// Why a step failed: the store did, or the kept rows do not read back.
#[derive(Debug)]
pub enum KeptError<E> {
    Rows(E),
    Json(serde_json::Error),
}

impl<E> From<serde_json::Error> for KeptError<E> {
    fn from(error: serde_json::Error) -> Self {
        KeptError::Json(error)
    }
}

/// Where a member's key is in its value.
#[derive(Clone, Copy)]
enum Key {
    /// The value itself.
    Whole,
    /// An element of a tuple.
    At(usize),
    /// A field of a struct.
    Field(&'static str),
    /// Fields of a struct, joined.
    Fields(&'static [&'static str]),
    /// Never looked up by key.
    None,
    /// A map: its own key, with the count as the value.
    Map,
}

/// Every field of [`Facts`] kept as member rows. One that an event's load
/// names a key from ([`Load::KeyedWith`]) comes before the one that uses it.
const COLLECTIONS: &[(&str, Key)] = &[
    ("member_parks", Key::Field("node")),
    ("questions", Key::None),
    ("captures", Key::Whole),
    ("ruled_out", Key::Whole),
    ("failed_last", Key::None),
    ("main_red_tests", Key::None),
    ("main_red_checks", Key::None),
    ("lost", Key::Whole),
    ("token_lost", Key::Whole),
    ("pushed_all", Key::Whole),
    ("merges_sent", Key::Whole),
    ("rerun_tests", Key::None),
    ("rerun_checks", Key::None),
    ("rerun_runs", Key::None),
    ("cancelled_runs", Key::Field("run")),
    ("cancelled_reruns", Key::None),
    ("reviewed", Key::Whole),
    ("clean_repeats", Key::At(0)),
    ("reviewed_nodes", Key::Whole),
    ("placed_reviews", Key::None),
    ("raised_under", Key::At(1)),
    ("last_reviews", Key::Fields(&["kind", "node", "commit"])),
    ("author_family_jobs", Key::Whole),
    ("author_family_nodes", Key::Whole),
    ("open_findings", Key::Whole),
    ("surveyor", Key::Whole),
    ("fix_findings", Key::Whole),
    ("fix_unclaimed", Key::Whole),
    ("fix_evidence_notes", Key::None),
    ("fix_claims", Key::None),
    ("evidence", Key::At(0)),
    ("verify_failed", Key::At(0)),
    ("causes", Key::At(0)),
    ("ruled", Key::Whole),
    ("unquoted", Key::Whole),
    ("gap_ruled", Key::Whole),
    ("verify_counted", Key::Whole),
    ("settled", Key::Whole),
    ("beside", Key::Whole),
    ("left_open", Key::At(0)),
    ("repairs", Key::None),
    ("resolution", Key::None),
    ("check_worktrees_removed", Key::Whole),
    ("approvals", Key::At(1)),
    ("retried", Key::None),
    ("stopped", Key::At(0)),
    ("commands", Key::Field("commit")),
    ("node_runs", Key::Map),
    ("plan_verdicts", Key::None),
    ("plan_findings", Key::None),
    ("check_results", Key::Whole),
    ("flake_asked_runs", Key::None),
];

/// The collections a ticket's review rounds are worked out from: `place` gives
/// the same `rounds` with every other one empty. Each append works them out,
/// so it reads these alone. The test build checks it beside every fold.
pub const ROUNDS_READ: &[&str] = &[
    "member_parks",
    "questions",
    "reviewed",
    "clean_repeats",
    "reviewed_nodes",
    "placed_reviews",
    "raised_under",
    "last_reviews",
    "author_family_nodes",
    "open_findings",
    "surveyor",
    "verify_failed",
    "causes",
    "ruled",
    "left_open",
    "resolution",
    "approvals",
    "commands",
    "node_runs",
    "plan_verdicts",
    "check_results",
];

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

impl Key {
    fn of(self, value: &Value) -> String {
        match self {
            Key::Whole => text(value),
            Key::At(index) => text(&value[index]),
            Key::Field(field) => text(&value[field]),
            Key::Fields(fields) => {
                let parts: Vec<String> = fields.iter().map(|field| text(&value[field])).collect();
                parts.join("/")
            }
            Key::None | Key::Map => String::new(),
        }
    }
}

/// The collections that grow with a ticket's heads. No reader of where a
/// ticket stands needs what they hold of an older head, so it reads the
/// members keyed by the head alone ([`AT_HEAD`]) and none of [`PUBLISHED`].
pub const AT_HEAD: &[&str] = &["commands", "approvals"];
/// Every commit the ticket published: only the conductor's steps ask.
pub const PUBLISHED: &str = "pushed_all";

/// Every collection's name.
pub fn names() -> impl Iterator<Item = &'static str> {
    COLLECTIONS.iter().map(|(name, _)| *name)
}

/// What an event needs of one collection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    /// Nothing: the event leaves it alone, or only adds to its end.
    Blind,
    /// Nothing: the event replaces or empties it.
    Replace,
    /// The last member: the event adds after it, changes it or empties the
    /// collection.
    Tail,
    /// The members under these keys; one may change or go.
    Keyed(Vec<String>),
    /// As `Keyed`, with the first element or whole value of each loaded
    /// member of another collection as a key too.
    KeyedWith(Vec<String>, &'static [&'static str]),
    /// The members under these keys, which the event puts at the end.
    Moved(Vec<String>),
    /// The members under these keys, which may change their key in place.
    InPlace(Vec<String>),
    /// Every member.
    All,
}

fn ids(ids: &[FindingId]) -> Vec<String> {
    ids.iter().map(|id| id.0.to_string()).collect()
}

fn sha(commit: &CommitSha) -> Vec<String> {
    vec![commit.0.clone()]
}

/// What `event` can touch, by collection. One not named is left alone or only
/// added to: a wrong or missing entry shows as a fold that differs, which the
/// test build checks at every prefix of every fold.
fn loads(event: &Event) -> Vec<(&'static str, Load)> {
    use Load::*;
    let mut loads = match event {
        Event::TicketReopened { .. } => {
            return COLLECTIONS
                .iter()
                .map(|(name, _)| *name)
                .filter(|name| !matches!(*name, "questions" | "captures" | "ruled_out"))
                .map(|name| (name, Replace))
                .collect();
        }
        Event::QuestionsAsked { .. } => vec![("questions", Replace)],
        Event::Diagnosed {
            verdict: Some(crate::values::runner::Diagnosis::NotFound { ruled_out }),
            ..
        } => vec![("ruled_out", Keyed(ruled_out.clone()))],
        Event::PlanVerified { .. } => vec![("plan_findings", Replace), ("plan_verdicts", Tail)],
        Event::MemberParked { member, .. } => {
            vec![("member_parks", Moved(vec![member.clone()]))]
        }
        Event::TicketPlaced { .. } => vec![
            ("member_parks", Replace),
            ("last_reviews", Replace),
            ("commands", Replace),
            ("plan_verdicts", All),
            ("placed_reviews", All),
            ("node_runs", Keyed(vec!["plan".to_string()])),
        ],
        Event::Checked { .. } | Event::CheckRerunPassed { .. } | Event::CheckFailed { .. } => {
            vec![
                ("failed_last", Replace),
                ("lost", Replace),
                ("token_lost", Replace),
            ]
        }
        Event::CheckMainRed { .. } => vec![
            ("main_red_tests", Replace),
            ("main_red_checks", Replace),
            ("lost", Replace),
            ("token_lost", Replace),
        ],
        Event::CommandPassed { commit, .. } => vec![
            ("commands", Keyed(sha(commit))),
            ("lost", Replace),
            ("token_lost", Replace),
        ],
        Event::CommandFailed { .. } => vec![("lost", Replace), ("token_lost", Replace)],
        Event::SecondReviewApproved { head, .. } => vec![("approvals", Keyed(sha(head)))],
        Event::SecondReviewCarried { to, .. } => vec![("approvals", Keyed(sha(to)))],
        Event::BuildMainRefreshed { .. }
        | Event::CeilingsRaised { .. }
        | Event::MainMerged { .. }
        | Event::MainMergedBeforeRerun { .. }
        | Event::MergeRepaired { .. } => vec![],
        Event::PushRebuilt { replaced, .. } => vec![("commands", InPlace(sha(replaced)))],
        Event::Built { .. } => cleared_reviews(Replace),
        Event::HeadAdopted { commit, .. } => {
            let mut loads = cleared_reviews(Replace);
            loads.push(("merges_sent", All));
            loads.push(("pushed_all", Keyed(sha(commit))));
            loads
        }
        Event::MergeHeadMoved { commit, .. } => {
            let mut loads = cleared_reviews(Tail);
            loads.push(("merges_sent", All));
            loads.push(("pushed_all", Keyed(sha(commit))));
            loads
        }
        Event::WorktreeMoved { .. } => cleared_reviews(Tail),
        Event::MergeResolved { full, .. } => {
            let mut loads = match full {
                Some(_) => cleared_reviews(Replace),
                None => vec![],
            };
            loads.push(("repairs", Tail));
            if full.is_some() {
                loads.push(("resolution", Replace));
            }
            loads
        }
        Event::Pushed { commit } => vec![("merges_sent", All), ("pushed_all", Keyed(sha(commit)))],
        Event::MergeAnswered { head, .. } => vec![("merges_sent", Keyed(sha(head)))],
        Event::Merged { .. } | Event::PrClosed { .. } => vec![("merges_sent", Replace)],
        Event::Parked(report) if report.reason == ParkReason::PrClosed => {
            vec![("merges_sent", Replace)]
        }
        Event::RerunRequested { .. } => vec![
            ("rerun_tests", All),
            ("rerun_checks", All),
            ("rerun_runs", All),
        ],
        Event::FlakeRerunAsked { .. } => vec![("flake_asked_runs", Replace)],
        Event::Reviewed {
            findings,
            kind,
            node,
            commit,
            job,
            ..
        } => {
            let node = node
                .as_deref()
                .unwrap_or(crate::values::event::default_review_node(*kind));
            let review = json!({"kind": kind, "node": node, "commit": commit});
            let review = Key::Fields(&["kind", "node", "commit"]).of(&review);
            let superseded = || KeyedWith(vec![], &["last_reviews"]);
            let mut loads = vec![
                ("clean_repeats", All),
                ("placed_reviews", All),
                ("raised_under", Keyed(ids(findings))),
                ("last_reviews", Moved(vec![review])),
                ("author_family_jobs", Keyed(vec![job.0.to_string()])),
                ("author_family_nodes", Moved(vec![node.to_string()])),
                ("open_findings", superseded()),
                ("surveyor", superseded()),
                ("left_open", superseded()),
                ("causes", Keyed(ids(findings))),
            ];
            if *kind == crate::values::ticket::ReviewKind::Merge {
                loads.push(("resolution", Replace));
            }
            loads
        }
        Event::CheckRepaired { .. } => fix_reset(),
        Event::Fixed {
            node: Some(node), ..
        } if node == FIX_CI_NODE => fix_reset(),
        Event::Fixed { findings, .. } => vec![
            ("beside", Keyed(ids(findings))),
            ("fix_findings", All),
            ("fix_unclaimed", All),
            ("fix_evidence_notes", All),
            ("fix_claims", All),
            ("unquoted", Replace),
        ],
        Event::CheckFixed { .. } => vec![
            ("fix_findings", Tail),
            ("fix_unclaimed", Tail),
            ("fix_evidence_notes", Tail),
            ("fix_claims", Tail),
        ],
        Event::FindingEvidence { finding, .. } => {
            vec![("evidence", Keyed(ids(&[*finding])))]
        }
        Event::VerifyFindingsKept { findings, .. } => {
            vec![("raised_under", Keyed(ids(findings)))]
        }
        Event::JobModelPicked { job, .. } => {
            vec![("author_family_jobs", Moved(vec![job.0.to_string()]))]
        }
        Event::Verified {
            job,
            open,
            surveyor,
            causes,
            unquoted,
            node,
            ..
        } => {
            let node = node.as_deref().unwrap_or("code_review");
            let given: Vec<FindingId> = causes.keys().copied().collect();
            vec![
                ("raised_under", Keyed(ids(open))),
                ("author_family_jobs", Keyed(vec![job.0.to_string()])),
                ("author_family_nodes", Moved(vec![node.to_string()])),
                ("verify_failed", All),
                ("causes", KeyedWith(ids(&given), &["verify_failed"])),
                (
                    "settled",
                    Keyed(ids(&[&open[..], surveyor, unquoted].concat())),
                ),
                ("gap_ruled", Keyed(ids(surveyor))),
                ("open_findings", Replace),
                ("surveyor", Replace),
                ("unquoted", All),
                ("beside", All),
                ("left_open", All),
                ("verify_counted", Replace),
            ]
        }
        Event::FindingDeferred { finding, .. } => closed_findings(&[*finding]),
        Event::FindingsSettled { findings, .. } => closed_findings(findings),
        Event::FindingsCauseSet { findings, .. } => vec![("causes", Keyed(ids(findings)))],
        Event::Unparked {
            findings, causes, ..
        } => {
            let given: Vec<FindingId> = causes.keys().copied().collect();
            vec![
                ("cancelled_reruns", Replace),
                ("member_parks", Replace),
                ("lost", Replace),
                ("token_lost", Replace),
                ("open_findings", All),
                ("causes", KeyedWith(ids(&given), &["open_findings"])),
                ("verify_counted", All),
                ("left_open", All),
                ("surveyor", Keyed(ids(findings))),
            ]
        }
        Event::HostCheckFailed { .. } => return vec![("check_results", All)],
        Event::Other { name, payload } if name == crate::values::event::CI_CANCELLED_FOR_FIX => {
            match serde_json::from_value::<super::CancelledRun>(payload.clone()) {
                Ok(run) => vec![("cancelled_runs", Moved(vec![run.run.to_string()]))],
                Err(_) => vec![],
            }
        }
        Event::Other { name, payload } if name == crate::values::event::CI_REQUEUED => {
            vec![("cancelled_runs", Keyed(vec![text(&payload["run"])]))]
        }
        _ => vec![],
    };
    if moves_head(event) {
        loads.extend([("lost", Tail), ("token_lost", Tail)]);
    }
    if let Some(node) = event.ran() {
        loads.push(("node_runs", Keyed(vec![node.to_string()])));
    }
    loads.push(("check_results", Tail));
    loads
}

/// The events that can put the ticket on another head.
fn moves_head(event: &Event) -> bool {
    matches!(
        event,
        Event::BuildMainRefreshed { .. }
            | Event::Built { .. }
            | Event::CeilingsRaised { .. }
            | Event::CheckRepaired { .. }
            | Event::WorktreeMoved { .. }
            | Event::PushRebuilt { .. }
            | Event::HeadAdopted { .. }
            | Event::MergeHeadMoved { .. }
            | Event::MainMerged { .. }
            | Event::MergeRepaired { .. }
            | Event::MainMergedBeforeRerun { .. }
            | Event::Fixed { .. }
            | Event::CheckFixed { .. }
    )
}

/// The reviews are cleared, for certain (`Replace`) or perhaps (`Tail`).
fn cleared_reviews(load: Load) -> Vec<(&'static str, Load)> {
    vec![
        ("reviewed", load.clone()),
        ("reviewed_nodes", load),
        ("clean_repeats", Load::All),
        ("placed_reviews", Load::All),
    ]
}

/// A repair that may start a verify of its own, on a head a review read.
fn fix_reset() -> Vec<(&'static str, Load)> {
    [
        "reviewed_nodes",
        "fix_findings",
        "fix_unclaimed",
        "fix_evidence_notes",
        "fix_claims",
        "unquoted",
    ]
    .map(|name| (name, Load::Tail))
    .to_vec()
}

fn closed_findings(findings: &[FindingId]) -> Vec<(&'static str, Load)> {
    ["open_findings", "surveyor", "left_open"]
        .map(|name| (name, Load::Keyed(ids(findings))))
        .to_vec()
}

/// The findings a loaded member names: a review's, or the member's own.
fn named(collection: &str, value: &Value) -> Vec<String> {
    match collection {
        "last_reviews" => value["findings"]
            .as_array()
            .map(|ids| ids.iter().map(text).collect())
            .unwrap_or_default(),
        "verify_failed" => vec![text(&value[0])],
        _ => vec![text(value)],
    }
}

fn read<R: Rows>(
    rows: &R,
    collection: &str,
    load: &Load,
    loaded: &[(&'static str, Vec<Row>)],
) -> Result<Vec<Row>, R::Error> {
    let keyed = |keys: &[String]| match keys.is_empty() {
        true => Ok(Vec::new()),
        false => rows.keyed(collection, keys),
    };
    match load {
        Load::Blind | Load::Replace => Ok(Vec::new()),
        Load::Tail => Ok(rows.tail(collection)?.into_iter().collect()),
        Load::Keyed(keys) | Load::Moved(keys) | Load::InPlace(keys) => keyed(keys),
        Load::KeyedWith(keys, from) => {
            let mut keys = keys.clone();
            for (name, rows) in loaded.iter().filter(|(name, _)| from.contains(name)) {
                keys.extend(rows.iter().flat_map(|row| named(name, &row.value)));
            }
            keyed(&keys)
        }
        Load::All => rows.all(collection),
    }
}

/// Write what one event changed of `collection`: `before` is what was loaded,
/// `after` what the step left of it. Members kept stay at their ordinals, the
/// rest go, and new ones follow the last.
fn write<R: Rows>(
    rows: &mut R,
    collection: &str,
    load: &Load,
    before: &[Row],
    after: &[(String, Value)],
) -> Result<(), R::Error> {
    let mut left = after.iter().peekable();
    match load {
        Load::Replace => rows.clear(collection)?,
        Load::Tail if !before.is_empty() && left.peek().is_none() => rows.clear(collection)?,
        Load::Moved(_) => {
            for row in before {
                rows.remove(collection, row.ordinal)?;
            }
        }
        Load::InPlace(_) if before.len() == after.len() => {
            for (row, (key, value)) in before.iter().zip(left.by_ref()) {
                replace(rows, collection, row, key, value)?;
            }
        }
        _ => {
            for row in before {
                match left.next_if(|(key, _)| *key == row.key) {
                    Some((key, value)) => replace(rows, collection, row, key, value)?,
                    None => rows.remove(collection, row.ordinal)?,
                }
            }
        }
    }
    if left.peek().is_none() {
        return Ok(());
    }
    let next = rows.tail(collection)?.map_or(0, |row| row.ordinal + 1);
    for (ordinal, (key, value)) in (next..).zip(left) {
        let row = Row {
            ordinal,
            key: key.clone(),
            value: value.clone(),
        };
        rows.put(collection, &row)?;
    }
    Ok(())
}

fn replace<R: Rows>(
    rows: &mut R,
    collection: &str,
    row: &Row,
    key: &str,
    value: &Value,
) -> Result<(), R::Error> {
    if row.key == key && row.value == *value {
        return Ok(());
    }
    let row = Row {
        ordinal: row.ordinal,
        key: key.to_string(),
        value: value.clone(),
    };
    rows.put(collection, &row)
}

/// Take `collection` out of the facts' JSON, as keys and values in order.
fn members(facts: &mut Map<String, Value>, name: &str, key: Key) -> Vec<(String, Value)> {
    match facts.remove(name) {
        Some(Value::Array(values)) => values
            .into_iter()
            .map(|value| (key.of(&value), value))
            .collect(),
        Some(Value::Object(counts)) => counts.into_iter().collect(),
        _ => Vec::new(),
    }
}

fn field(rows: &[Row], key: Key) -> Value {
    match key {
        Key::Map => rows
            .iter()
            .map(|row| (row.key.clone(), row.value.clone()))
            .collect::<Map<_, _>>()
            .into(),
        _ => rows.iter().map(|row| row.value.clone()).collect(),
    }
}

/// The scalar value with these members put back.
fn state(scalar: &Value, loaded: &[(&'static str, Vec<Row>)]) -> serde_json::Result<EventState> {
    let mut whole = scalar.clone();
    for (name, key) in COLLECTIONS {
        if let Some((_, rows)) = loaded.iter().find(|(known, _)| known == name)
            && !rows.is_empty()
        {
            whole["facts"][*name] = field(rows, *key);
        }
    }
    serde_json::from_value(whole)
}

/// The members of one collection, by key and in order.
type Taken = Vec<(String, Value)>;

/// The scalar value of a state, with every collection taken out.
fn split(state: &EventState) -> serde_json::Result<(Value, Vec<Taken>)> {
    let mut whole = serde_json::to_value(state)?;
    let mut taken = Vec::with_capacity(COLLECTIONS.len());
    if let Some(facts) = whole["facts"].as_object_mut() {
        for (name, key) in COLLECTIONS {
            taken.push(members(facts, name, *key));
        }
    }
    Ok((whole, taken))
}

/// The scalar value and the member rows of a whole state, for a store that
/// fills a ticket from its history.
#[allow(clippy::type_complexity)]
pub fn whole(state: &EventState) -> serde_json::Result<(Value, Vec<(&'static str, Row)>)> {
    let (scalar, taken) = split(state)?;
    let mut rows = Vec::new();
    for ((name, _), members) in COLLECTIONS.iter().zip(taken) {
        for (ordinal, (key, value)) in (0..).zip(members) {
            rows.push((
                *name,
                Row {
                    ordinal,
                    key,
                    value,
                },
            ));
        }
    }
    Ok((scalar, rows))
}

/// The state a scalar value and all its member rows hold. `rows` are in order
/// within each collection.
pub fn restore(
    scalar: &Value,
    rows: impl IntoIterator<Item = (String, Row)>,
) -> serde_json::Result<EventState> {
    let mut loaded: Vec<(&'static str, Vec<Row>)> = Vec::new();
    for (collection, row) in rows {
        let Some((name, _)) = COLLECTIONS.iter().find(|(name, _)| *name == collection) else {
            continue;
        };
        match loaded.iter_mut().find(|(known, _)| known == name) {
            Some((_, rows)) => rows.push(row),
            None => loaded.push((*name, vec![row])),
        }
    }
    state(scalar, &loaded)
}

/// Bring a kept ticket forward by `event`: the new scalar value, with the
/// member rows changed in `rows`.
pub fn advance<R: Rows>(
    scalar: &Value,
    rows: &mut R,
    event: &Event,
) -> Result<Value, KeptError<R::Error>> {
    let wanted = loads(event);
    let mut loaded: Vec<(&'static str, Vec<Row>)> = Vec::new();
    for (name, _) in COLLECTIONS {
        if let Some((_, load)) = wanted.iter().find(|(known, _)| known == name) {
            let found = read(rows, name, load, &loaded).map_err(KeptError::Rows)?;
            loaded.push((*name, found));
        }
    }
    let mut state = state(scalar, &loaded)?;
    state.advance(event);
    let (next, taken) = split(&state)?;
    for ((name, _), after) in COLLECTIONS.iter().zip(taken) {
        let load = wanted.iter().find(|(known, _)| known == name);
        let load = load.map_or(&Load::Blind, |(_, load)| load);
        let before = loaded.iter().find(|(known, _)| known == name);
        let before = before.map_or(&[][..], |(_, rows)| rows);
        write(rows, name, load, before, &after).map_err(KeptError::Rows)?;
    }
    Ok(next)
}

/// The scalar value of a ticket with no event.
pub fn empty() -> serde_json::Result<Value> {
    split(&EventState::default()).map(|(scalar, _)| scalar)
}

/// An event inside the kept state. A stored event of a name this build does
/// not know is kept as its name and payload, which the event's own form drops.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum KeptEvent {
    Other(String, Value),
    Known(Box<Event>),
}

impl From<&Event> for KeptEvent {
    fn from(event: &Event) -> Self {
        match event {
            Event::Other { name, payload } => KeptEvent::Other(name.clone(), payload.clone()),
            known => KeptEvent::Known(Box::new(known.clone())),
        }
    }
}

impl From<KeptEvent> for Event {
    fn from(event: KeptEvent) -> Self {
        match event {
            KeptEvent::Other(name, payload) => Event::Other { name, payload },
            KeptEvent::Known(event) => *event,
        }
    }
}

/// `Facts::last_done`.
pub(super) mod event {
    use super::{Event, KeptEvent};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(event: &Option<Event>, to: S) -> Result<S::Ok, S::Error> {
        event.as_ref().map(KeptEvent::from).serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Event>, D::Error> {
        Ok(Option::<KeptEvent>::deserialize(from)?.map(Event::from))
    }
}

/// `Facts::repeated`.
pub(super) mod counted_event {
    use super::{Event, KeptEvent};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Counted = Option<(Event, u32)>;

    pub fn serialize<S: Serializer>(counted: &Counted, to: S) -> Result<S::Ok, S::Error> {
        let kept = counted.as_ref();
        kept.map(|(event, count)| (KeptEvent::from(event), count))
            .serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Counted, D::Error> {
        let kept = Option::<(KeptEvent, u32)>::deserialize(from)?;
        Ok(kept.map(|(event, count)| (event.into(), count)))
    }
}

#[cfg(test)]
mod memory;
#[cfg(test)]
pub(super) fn beside() -> memory::Beside {
    memory::Beside::new()
}
