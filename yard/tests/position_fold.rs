//! Random event sequences against the position fold.
//!
//! A seeded generator plays tickets the way the conductor and the roles around
//! it do: it derives the position, runs the step it names with a random
//! outcome, and between passes lets the outside act (a commit by hand, an
//! unpark, a settle, an answer, a close, an event another module appends) and
//! GitHub answer with a random PR read. After every event it derives the
//! position again and checks the invariants below, so the first failure is on
//! the shortest prefix that fails. A failure prints its seed;
//! `FOLD_SEED=<n> cargo test --test suite position_fold::` replays one.

use crate::hermetic;

use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use yard::conductor::{
    Derived, Event, Facts, Full, ParkReason, ParkReport, Position, Rounds, Step, place, position,
};
use yard::dispatcher;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::Worktree;
use yard::ports::github::{
    Check, CheckState, Mergeable, PrRead, PrSnapshot, PrState, PrWait, RunAttempt,
};
use yard::ports::job_runner::JobKind;
use yard::store::{EventRow, NewTicket, ReviewKind, Store, TicketKind};
use yard::types::{
    CommitSha, FindingId, IssueNumber, JobId, PrNumber, ReviewId, TicketId, Tier, Timestamp,
};

/// Sequences the generator plays per test.
const SEQUENCES: u64 = 10_000;
/// A sequence ends at this many events, or this many passes.
const MAX_EVENTS: usize = 60;
const MAX_PASSES: usize = 150;

// ---------------------------------------------------------------------------
// The invariants

/// How a record, its fold and a PR read become a position: the fold under
/// test, or a mutant that shows a check can fail.
type Derive = fn(TicketKind, &[Event], &Facts, Option<&PrRead>) -> Derived;

/// A record's fold, or what [`Facts::fold`] panicked with.
type Folded = Result<Facts, String>;

/// Fold `events` with `fold`, catching a panic.
fn fold_caught(fold: fn(&[Event]) -> Facts, events: &[Event]) -> Folded {
    catch_unwind(AssertUnwindSafe(|| fold(events))).map_err(|panic| panic_text(&panic))
}

/// The fold under test: [`position`] for a record already folded.
fn the_fold(kind: TicketKind, _: &[Event], facts: &Facts, pr: Option<&PrRead>) -> Derived {
    place(kind.into(), facts, pr)
}

/// One record and PR read, with the position `derive` gives it and the model
/// of the record, each worked out at most once for every invariant.
struct Case<'a> {
    kind: TicketKind,
    events: &'a [Event],
    pr: Option<&'a PrRead>,
    derive: Derive,
    /// The position, or what `derive` panicked with.
    position: Result<Position, String>,
    model: OnceCell<Model>,
}

impl<'a> Case<'a> {
    /// `facts` is the record's fold, or what the fold panicked with.
    fn new(
        derive: Derive,
        kind: TicketKind,
        events: &'a [Event],
        facts: &Folded,
        pr: Option<&'a PrRead>,
    ) -> Self {
        let position = match facts {
            Ok(facts) => catch_unwind(AssertUnwindSafe(|| {
                derive(kind, events, facts, pr).position
            }))
            .map_err(|panic| panic_text(&panic)),
            Err(panic) => Err(format!("in the fold of the record: {panic}")),
        };
        Case {
            kind,
            events,
            pr,
            derive,
            position,
            model: OnceCell::new(),
        }
    }

    fn model(&self) -> &Model {
        self.model.get_or_init(|| Model::of(self.events))
    }

    fn merges(&self) -> bool {
        self.position == Ok(Position::Run(Step::Merge))
    }
}

struct Invariant {
    name: &'static str,
    check: fn(&Case) -> Result<(), String>,
}

/// Every invariant, in the order they are checked.
const ALL: &[Invariant] = &[
    NEVER_PANICS,
    OPEN_FINDING_NEVER_MERGES,
    A_PARK_HOLDS,
    MERGE_NEEDS_CI_ON_THE_READ_HEAD,
    AFTER_MERGE_IS_TERMINAL,
    AN_UNREAD_HEAD_NEVER_MERGES,
    AN_OWNED_PARK_HOLDS,
    THE_DISPATCHER_HOLDS_EVERY_PARK,
];

const NEVER_PANICS: Invariant = Invariant {
    name: "the fold never panics",
    check: |case| match &case.position {
        Ok(_) => Ok(()),
        Err(panic) => Err(format!("panicked: {panic}")),
    },
};

const OPEN_FINDING_NEVER_MERGES: Invariant = Invariant {
    name: "a ticket with an open finding never reaches Merge",
    check: |case| {
        if case.merges() && !case.model().open.is_empty() {
            return Err(format!("merges with open findings {:?}", case.model().open));
        }
        Ok(())
    },
};

const MERGE_NEEDS_CI_ON_THE_READ_HEAD: Invariant = Invariant {
    name: "Merge needs a passed CI on the head the latest reviews read",
    check: |case| {
        if !case.merges() {
            return Ok(());
        }
        let model = case.model();
        if model.head.is_none() || model.latest_read != model.head {
            return Err(format!(
                "merges head {:?}; the latest review or verify read {:?}",
                model.head, model.latest_read
            ));
        }
        if model.ci_passed != model.head {
            return Err(format!(
                "merges head {:?}; CI last passed on {:?}",
                model.head, model.ci_passed
            ));
        }
        Ok(())
    },
};

const A_PARK_HOLDS: Invariant = Invariant {
    name: "a parked ticket's position is a park until an unpark, answer or settle",
    check: |case| {
        // A park the fold itself gave, recorded: with the same PR read and
        // nothing since that releases it, the position is still a park.
        // Parks a step or `yardd` writes (a failed job, a missing CI run)
        // are held by the dispatcher, not by the fold: `parked` is a record,
        // not a state.
        let Some(at) = case.events.iter().rposition(releases_or_parks) else {
            return Ok(());
        };
        if !matches!(case.events[at], Event::Parked(_)) {
            return Ok(());
        }
        let parks = case.events[..at]
            .iter()
            .rev()
            .take_while(|event| matches!(event, Event::Parked(_)))
            .count();
        let before = &case.events[..at - parks];
        let derived = fold_before_park(before, |facts| {
            (case.derive)(case.kind, before, facts, case.pr)
        });
        let Position::Park(report) = derived.position else {
            return Ok(());
        };
        match &case.position {
            Ok(Position::Park(_)) | Err(_) => Ok(()),
            Ok(other) => Err(format!(
                "the record parked with {:?} and the position is now {other:?}",
                report.reason
            )),
        }
    },
};

thread_local! {
    /// The last record [`fold_before_park`] folded, and its fold.
    static BEFORE_PARK: RefCell<(Vec<Event>, Facts)> = RefCell::default();
}

/// `derive` on [`Facts::fold`] of the record before a park. The park check
/// asks for the same fold every pass while a ticket is parked, so the last is
/// kept.
fn fold_before_park(before: &[Event], derive: impl FnOnce(&Facts) -> Derived) -> Derived {
    BEFORE_PARK.with_borrow_mut(|(events, facts)| {
        if events.as_slice() != before {
            *facts = Facts::fold(before);
            *events = before.to_vec();
        }
        derive(facts)
    })
}

/// The parks the fold owns hold in the fold until their unpark: after a
/// `merge_conflict` or `merge_refused` park, a PR read that parked the record
/// before it parks it still, whatever else is recorded (an answer, a settle,
/// a commit by hand), until `unparked` or `close.requested`. The fold keeps
/// the count that gave such a park until its unpark (contracts.md, `parked`
/// and `merge.refused`). A read that would not have parked it may run on.
/// Every other park is a record, not a state, and the dispatcher holds it
/// ([`THE_DISPATCHER_HOLDS_EVERY_PARK`]).
const AN_OWNED_PARK_HOLDS: Invariant = Invariant {
    name: "a merge_conflict or merge_refused park holds in the fold until its unpark",
    check: |case| {
        let Some(at) = case.events.iter().rposition(stops_or_releases) else {
            return Ok(());
        };
        let Event::Parked(report) = &case.events[at] else {
            return Ok(());
        };
        if !OWNED_PARKS.contains(&report.reason) {
            return Ok(());
        }
        let before = &case.events[..at];
        let derived = fold_before_park(before, |facts| {
            (case.derive)(case.kind, before, facts, case.pr)
        });
        if !matches!(derived.position, Position::Park(_)) {
            return Ok(());
        }
        match &case.position {
            Ok(Position::Park(_)) | Err(_) => Ok(()),
            Ok(other) => Err(format!(
                "the record parked with {:?} at {:?} and the position is now {other:?}",
                report.reason, report.step
            )),
        }
    },
};

/// The parks the fold holds until their unpark.
const OWNED_PARKS: [ParkReason; 2] = [ParkReason::MergeConflict, ParkReason::MergeRefused];

thread_local! {
    /// Converted rows for the last checked prefix; the generator normally
    /// extends it by one event, or checks it again with another PR read.
    static DISPATCH_ROWS: RefCell<(Vec<Event>, Vec<EventRow>)> = RefCell::default();
}

/// Every park, whoever wrote it, stops the ticket in the dispatcher until
/// an unpark or a close request.
const THE_DISPATCHER_HOLDS_EVERY_PARK: Invariant = Invariant {
    name: "the dispatcher holds every park until an unpark or a close request",
    check: |case| {
        let Some(Event::Parked(report)) = case
            .events
            .iter()
            .rev()
            .find(|event| stops_or_releases(event))
        else {
            return Ok(());
        };
        DISPATCH_ROWS.with_borrow_mut(|(events, rows)| {
            let shared = events
                .iter()
                .zip(case.events)
                .take_while(|(a, b)| a == b)
                .count();
            events.truncate(shared);
            rows.truncate(shared);
            for event in &case.events[shared..] {
                let (name, payload) = event.to_row().map_err(|error| error.to_string())?;
                rows.push(EventRow {
                    seq: rows.len() as i64 + 1,
                    ticket: TicketId(1),
                    name,
                    payload,
                    at: Timestamp(0),
                });
                events.push(event.clone());
            }
            match dispatcher::stopped(rows) {
                Some(_) => Ok(()),
                None => Err(format!(
                    "the record parked with {:?} at {:?} and the dispatcher reads no stop",
                    report.reason, report.step
                )),
            }
        })
    },
};

/// A `parked`, `unparked` or `close.requested`: the events the dispatcher
/// stops and releases a ticket on.
fn stops_or_releases(event: &Event) -> bool {
    matches!(
        event,
        Event::Parked(_) | Event::Unparked { .. } | Event::CloseRequested { .. }
    )
}

/// A park, or an event that releases one: an unpark, an answer, a settle,
/// or what ends a park by its own rule (a close request, an acknowledgement
/// of the rounds).
fn releases_or_parks(event: &Event) -> bool {
    matches!(
        event,
        Event::Parked(_)
            | Event::Unparked { .. }
            | Event::QuestionsAnswered { .. }
            | Event::FindingsSettled { .. }
            | Event::CloseRequested { .. }
            | Event::RoundsAcknowledged { .. }
    )
}

const AFTER_MERGE_IS_TERMINAL: Invariant = Invariant {
    name: "after_merge.done is terminal",
    check: |case| match &case.position {
        Ok(other) if *other != Position::Finished && case.model().finished => {
            Err(format!("after after_merge.done the position is {other:?}"))
        }
        _ => Ok(()),
    },
};

const AN_UNREAD_HEAD_NEVER_MERGES: Invariant = Invariant {
    name: "a head no review has read is never merged",
    check: |case| {
        if !case.merges() {
            return Ok(());
        }
        let model = case.model();
        match &model.head {
            Some(head) if !model.read.contains(head) => Err(format!(
                "merges head {head}, which no review or verify read; they read {:?}",
                model.read
            )),
            _ => Ok(()),
        }
    },
};

/// The fold of `events` equals the fold of the same events stored and read
/// back. On a difference, names the shortest prefix that differs.
fn same_fold(events: &[Event], read: &[Event]) -> Result<(), String> {
    if events.len() != read.len() {
        return Err(format!(
            "{} events stored, {} read back",
            events.len(),
            read.len()
        ));
    }
    if Facts::fold(events) == Facts::fold(read) {
        return Ok(());
    }
    let n = (1..=events.len())
        .find(|&n| Facts::fold(&events[..n]) != Facts::fold(&read[..n]))
        .unwrap_or(events.len());
    Err(format!(
        "the fold differs from the first {n} events on: stored {:?}, read back {:?}",
        events[n - 1],
        read[n - 1]
    ))
}

/// What the invariants judge the fold against, worked out from the record
/// apart from the fold.
#[derive(Default)]
struct Model {
    head: Option<CommitSha>,
    ci_passed: Option<CommitSha>,
    /// Every commit a review or verify read. A merge of main on a read head
    /// counts as read: it asks for no new review.
    read: Vec<CommitSha>,
    latest_read: Option<CommitSha>,
    open: Vec<FindingId>,
    settled: Vec<FindingId>,
    finished: bool,
}

impl Model {
    fn of(events: &[Event]) -> Model {
        let mut model = Model::default();
        for event in events {
            match event {
                Event::Built { commit, .. }
                | Event::CheckRepaired { commit, .. }
                | Event::WorktreeMoved { commit }
                | Event::HeadAdopted { commit, .. }
                | Event::Fixed { commit, .. } => model.head = Some(commit.clone()),
                // A merge of main changes no reviewed code unless its
                // `merge.resolved` (below) says it does.
                Event::MainMerged { commit, .. }
                | Event::MainMergedBeforeRerun { commit, .. }
                | Event::MergeRepaired { commit, .. } => {
                    if model.head.is_some() && model.head == model.latest_read {
                        model.read.push(commit.clone());
                        model.latest_read = Some(commit.clone());
                    }
                    model.head = Some(commit.clone());
                }
                // The resolution is code no review read until its own does.
                Event::MergeResolved { commit, .. } => {
                    model.read.retain(|read| read != commit);
                    if model.latest_read.as_ref() == Some(commit) {
                        model.latest_read = None;
                    }
                }
                // A head not pushed yet stays the head.
                Event::MergeHeadMoved { from, commit, .. } => {
                    if model.head.as_ref() == Some(from) {
                        model.head = Some(commit.clone());
                    }
                }
                Event::CiPassed { commit, .. } => model.ci_passed = Some(commit.clone()),
                Event::Reviewed {
                    commit, findings, ..
                } => {
                    model.read(commit);
                    let fresh = findings.iter().filter(|id| !model.settled.contains(id));
                    model.open.extend(fresh);
                }
                Event::Verified { commit, open, .. } => {
                    model.read(commit);
                    model.open = open.clone();
                    model.open.retain(|id| !model.settled.contains(id));
                }
                Event::FindingsSettled { findings, .. } => {
                    model.settled.extend(findings);
                    model.open.retain(|id| !findings.contains(id));
                }
                Event::AfterMerge { .. } => model.finished = true,
                _ => {}
            }
        }
        model
    }

    fn read(&mut self, commit: &CommitSha) {
        self.read.push(commit.clone());
        self.latest_read = Some(commit.clone());
    }
}

// ---------------------------------------------------------------------------
// The runner

struct Failure {
    seed: u64,
    invariant: &'static str,
    detail: String,
    kind: TicketKind,
    prefix: Vec<Event>,
    pr: Option<PrRead>,
}

impl Failure {
    fn report(&self) -> String {
        let seed = self.seed;
        let mut text = format!(
            "invariant failed: {}\n  {}\n  seed {seed} (replay: FOLD_SEED={seed} cargo test --test suite position_fold::), a {:?} ticket\n  shortest failing prefix, {} events:\n",
            self.invariant,
            self.detail,
            self.kind,
            self.prefix.len()
        );
        for (index, event) in self.prefix.iter().enumerate() {
            let (name, payload) = event.to_row().unwrap_or_default();
            text.push_str(&format!("    {:>2}. {name} {payload}\n", index + 1));
        }
        text.push_str(&format!("  PR read: {:?}\n", self.pr));
        text
    }
}

/// The seeds to play: every one, or the one `FOLD_SEED` names.
fn seeds(count: u64) -> Vec<u64> {
    match hermetic::opt_in("FOLD_SEED") {
        Some(seed) => vec![seed.parse().expect("FOLD_SEED is a number")],
        None => (0..count).collect(),
    }
}

fn check(invariants: &[Invariant], case: &Case) -> Result<(), (&'static str, String)> {
    for invariant in invariants {
        let checked = catch_unwind(AssertUnwindSafe(|| (invariant.check)(case)));
        let result =
            checked.unwrap_or_else(|panic| Err(format!("panicked: {}", panic_text(&panic))));
        result.map_err(|detail| (invariant.name, detail))?;
    }
    Ok(())
}

/// Called by a player after every event with the record, its fold, the PR
/// read and the ticket's kind; returns the position, or `None` to stop at a failure.
type Checker<'a> =
    dyn FnMut(&[Event], &Folded, Option<&PrRead>, TicketKind) -> Option<Position> + 'a;

/// Plays one sequence from a seed, calling the checker after every event,
/// and returns the events it played.
type Player = fn(u64, &mut Checker) -> Vec<Event>;

/// One sequence in this many goes through the store; in the rest each event
/// goes through the row and JSON text the store keeps, which is what can lose
/// a field. The store takes about 2 ms a sequence in a debug build, too slow
/// for all of them; the 200 a test stores hold every event kind many times
/// over.
const ROUND_TRIP_EVERY: u64 = 50;

/// Play every seed against `invariants`, and when `round_trip`, check each
/// sequence reads back the same: every [`ROUND_TRIP_EVERY`]th through the
/// store, compared by its fold, the others event by event through rows and
/// JSON text. An event that reads back equal folds equal.
/// Panics with the first failure's report and a count of failing seeds per
/// invariant.
fn run(invariants: &[Invariant], round_trip: bool, play: Player) {
    let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(0)))).unwrap();
    let mut rows_checked = HashSet::new();
    let mut failures: Vec<Failure> = Vec::new();
    for seed in seeds(SEQUENCES) {
        let mut failure = None;
        let events = play(seed, &mut |events, facts, pr, kind| {
            let case = Case::new(the_fold, kind, events, facts, pr);
            match check(invariants, &case) {
                Ok(()) => case.position.ok(),
                Err((invariant, detail)) => {
                    failure = Some(Failure {
                        seed,
                        invariant,
                        detail,
                        kind,
                        prefix: events.to_vec(),
                        pr: pr.cloned(),
                    });
                    None
                }
            }
        });
        if failure.is_none() && round_trip {
            let read = match seed % ROUND_TRIP_EVERY {
                0 => read_back(&store, &events).and_then(|read| same_fold(&events, &read)),
                _ => rows_read_back(&events, &mut rows_checked),
            };
            if let Err(detail) = read {
                failure = Some(Failure {
                    seed,
                    invariant: "the fold of a sequence equals the fold of it read back from a store",
                    detail,
                    kind: TicketKind::Task,
                    prefix: events,
                    pr: None,
                });
            }
        }
        failures.extend(failure);
    }
    if let Some(first) = failures.first() {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for failure in &failures {
            match counts
                .iter_mut()
                .find(|(name, _)| *name == failure.invariant)
            {
                Some((_, count)) => *count += 1,
                None => counts.push((failure.invariant, 1)),
            }
        }
        panic!("{}failing seeds per invariant: {counts:?}", first.report());
    }
}

/// Turn each event into the row the store keeps, its payload as JSON text,
/// and read it back; it must equal the event. `checked` holds the events
/// already read back, by their debug text, so each is checked once: keying
/// by the row instead would pass a second event whose row dropped a field.
fn rows_read_back(events: &[Event], checked: &mut HashSet<String>) -> Result<(), String> {
    for (index, event) in events.iter().enumerate() {
        if !checked.insert(format!("{event:?}")) {
            continue;
        }
        let (name, payload) = event.to_row().map_err(|error| error.to_string())?;
        let text = payload.to_string();
        let row = EventRow {
            seq: index as i64 + 1,
            ticket: TicketId(1),
            name,
            payload: serde_json::from_str(&text).map_err(|error| error.to_string())?,
            at: Timestamp(0),
        };
        let read = Event::from_row(&row).map_err(|error| format!("{}: {error}", row.name))?;
        if read != *event {
            return Err(format!(
                "event {} reads back different: stored {event:?}, read back {read:?}",
                index + 1
            ));
        }
    }
    Ok(())
}

/// Append `events` to a new ticket in `store` and read them back.
fn read_back(store: &Store, events: &[Event]) -> Result<Vec<Event>, String> {
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/repo".to_string(),
            title: "A ticket".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .map_err(|error| error.to_string())?
        .id;
    let rows = events
        .iter()
        .map(|event| event.to_row().map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    store
        .atomically(|| {
            for (name, payload) in &rows {
                store.append_event(ticket, name, payload)?;
            }
            Ok::<_, yard::store::StoreError>(())
        })
        .map_err(|error| error.to_string())?;
    let rows = store.events(ticket).map_err(|error| error.to_string())?;
    rows.iter()
        .map(|row| Event::from_row(row).map_err(|error| format!("{}: {error}", row.name)))
        .collect()
}

fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => text.to_string(),
        (_, Some(text)) => text.clone(),
        _ => "(no message)".to_string(),
    }
}

// ---------------------------------------------------------------------------
// The generator

/// splitmix64: a few lines, no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

fn sha(text: &str) -> CommitSha {
    CommitSha(text.to_string())
}

fn worktree() -> Worktree {
    Worktree {
        path: PathBuf::from("worktrees/t-1"),
        branch: "yard/t-1".to_string(),
    }
}

fn park(step: Step, reason: ParkReason) -> Event {
    Event::Parked(ParkReport {
        step,
        reason,
        seen: "seen".to_string(),
        logs: Vec::new(),
    })
}

/// One ticket's world: the record, and what git and GitHub hold beside it.
struct World {
    rng: Rng,
    kind: TicketKind,
    events: Vec<Event>,
    /// The worktree's real head: a commit by hand moves it past the record.
    git_head: Option<CommitSha>,
    commits: u32,
    findings: i64,
    jobs: i64,
    /// The dispatcher runs no pass until a release follows the last park.
    parked: bool,
}

impl World {
    fn new(seed: u64) -> World {
        let mut rng = Rng(seed);
        let kind = rng.pick(&[TicketKind::Task, TicketKind::Bug, TicketKind::Sweep]);
        World {
            rng,
            kind,
            events: Vec::new(),
            git_head: None,
            commits: 0,
            findings: 0,
            jobs: 0,
            parked: false,
        }
    }

    fn commit(&mut self, prefix: &str) -> CommitSha {
        self.commits += 1;
        sha(&format!("{prefix}{}", self.commits))
    }

    fn job(&mut self) -> JobId {
        self.jobs += 1;
        JobId(self.jobs)
    }

    fn finding(&mut self) -> FindingId {
        self.findings += 1;
        FindingId(self.findings)
    }

    fn push(&mut self, event: Event) {
        match &event {
            Event::Parked(_) => self.parked = true,
            Event::Unparked { .. } => self.parked = false,
            _ => {}
        }
        self.events.push(event);
    }

    /// What GitHub answers about the PR, when there is one.
    fn read_pr(&mut self, facts: &Facts) -> Option<PrRead> {
        facts.pr?;
        let pushed = facts.pushed.clone().unwrap_or_else(|| sha("c0"));
        let roll = self.rng.below(100);
        if roll < 5 {
            return Some(PrRead::Wait(PrWait::NoChecks {
                mergeable: Mergeable::Unknown,
            }));
        }
        if roll < 8 {
            let seen = sha("c0");
            return Some(PrRead::Wait(PrWait::StaleHead { seen, pushed }));
        }
        if roll < 9 {
            return Some(PrRead::Moved {
                seen: sha("x1"),
                pushed,
            });
        }
        let state = match self.rng.below(100) {
            0 => PrState::Merged,
            1 => PrState::Closed,
            _ => PrState::Open,
        };
        let rerun: &[RunAttempt] = match &facts.rerun {
            Some(commit) if facts.pushed.as_ref() == Some(commit) => &facts.rerun_runs,
            _ => &[],
        };
        let mut checks = Vec::new();
        for run in 0..1 + self.rng.below(3) as i64 {
            let state = match self.rng.below(100) {
                0..75 => CheckState::Passed,
                75..90 => CheckState::Failed,
                _ => CheckState::Pending,
            };
            // After a rerun GitHub may go on showing the first attempt.
            let attempt = match rerun.iter().find(|asked| asked.run == run) {
                Some(asked) if self.rng.chance(60) => asked.attempt,
                Some(asked) => asked.attempt - 1,
                None => 1,
            };
            let run = (!self.rng.chance(5)).then_some(RunAttempt { run, attempt });
            let name = format!("check-{checks}", checks = checks.len());
            checks.push(Check {
                name,
                state,
                run,
                queued: false,
                platform: None,
                conclusion: state.conclusion(),
            });
        }
        Some(PrRead::Ready(PrSnapshot {
            head: pushed,
            state,
            checks,
            mergeable: match self.rng.chance(8) {
                true => Mergeable::Conflicting,
                false => Mergeable::Mergeable,
            },
            behind: self.rng.chance(8),
            draft: false,
            merge_commit: None,
        }))
    }

    /// The outside acts: a role, a person, or another module.
    fn outside(&mut self, facts: &Facts) {
        let release = |world: &mut World, event: Event| {
            world.push(event);
            if world.parked {
                world.push(Event::Unparked {
                    by: "flywheel".to_string(),
                    ruling: None,
                    findings: Vec::new(),
                    not_a_gap: false,
                    causes: Default::default(),
                    ci_job: None,
                    waive_proof: false,
                    recheck: false,
                    why: None,
                    pushed: None,
                });
            }
        };
        match self.rng.below(12) {
            0 | 1 if facts.worktree.is_some() => self.git_head = Some(self.commit("h")),
            2 if !self.parked => {
                let thread = self.rng.below(3);
                self.push(Event::Other {
                    name: "board.posted".to_string(),
                    payload: json!({ "thread": thread }),
                })
            }
            3 if !facts.questions.is_empty() && !facts.questions_answered => release(
                self,
                Event::QuestionsAnswered {
                    by: "surveyor".to_string(),
                },
            ),
            4 if !facts.surveyor.is_empty() => {
                let findings = facts.surveyor.clone();
                let by = "surveyor".to_string();
                release(
                    self,
                    Event::FindingsSettled {
                        findings,
                        by,
                        cause: Some(yard::store::Cause::Disputed),
                        ruling: None,
                    },
                );
            }
            5 if facts.fixes >= 5 => release(
                self,
                Event::RoundsAcknowledged {
                    by: "flywheel".to_string(),
                },
            ),
            6 | 7 if self.parked => self.push(Event::Unparked {
                by: "flywheel".to_string(),
                ruling: None,
                findings: Vec::new(),
                not_a_gap: false,
                causes: Default::default(),
                ci_job: None,
                waive_proof: false,
                recheck: false,
                why: None,
                pushed: None,
            }),
            8 if self.rng.chance(10) => self.push(Event::CloseRequested {
                reason: "won't do".to_string(),
                by: "surveyor".to_string(),
            }),
            9 if facts.worktree.is_some() && facts.raised.is_none() && !self.parked => {
                self.push(Event::TierRaised {
                    to: Tier::Deep,
                    paths: vec!["src/store/mod.rs".to_string()],
                })
            }
            10 if !self.parked => self.push(Event::JobRetried {
                job: JobId(self.jobs),
                kind: JobKind::Build,
                rule: "harness refused".to_string(),
                commit: facts.head.clone(),
                may_still_run: None,
                model: None,
                text: None,
                next: None,
            }),
            _ => {}
        }
    }

    /// Run `step` as the conductor does, with a random outcome.
    fn step(&mut self, step: Step, facts: &Facts, pr: Option<&PrRead>) {
        let head = facts.head.clone().unwrap_or_else(|| sha("c0"));
        let pushed = facts.pushed.clone().unwrap_or_else(|| sha("c0"));
        let moved = self.git_head.is_some() && self.git_head != facts.head;
        let job_failed = |world: &mut World| world.rng.chance(4);
        if matches!(step, Step::Build | Step::Fix | Step::Review | Step::Verify) && job_failed(self)
        {
            return self.push(park(step, ParkReason::JobFailed));
        }
        let event = match step {
            Step::Claim => Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: worktree(),
            },
            Step::Questions => {
                let questions = match self.rng.chance(15) {
                    true => vec!["Which flag name?".to_string()],
                    false => Vec::new(),
                };
                // The conductor appends questions and their park together.
                let job = self.job();
                self.push(Event::QuestionsAsked {
                    job,
                    questions,
                    description: Default::default(),
                    warning: None,
                    node: None,
                });
                if let Position::Park(report) =
                    position(self.kind.into(), &self.events, None).position
                {
                    self.push(Event::Parked(report));
                }
                return;
            }
            Step::Diagnose => Event::Diagnosed {
                job: self.job(),
                report: "logs/diagnose.log".to_string(),
                verdict: None,
                host_refused: None,
                node: None,
            },
            Step::Plan => Event::Planned {
                job: self.job(),
                plan: "the plan".to_string(),
                node: None,
            },
            Step::PlanVerify => Event::PlanVerified {
                job: self.job(),
                findings: Vec::new(),
                node: None,
            },
            Step::Build => {
                let commit = self.commit("c");
                self.git_head = Some(commit.clone());
                Event::Built {
                    job: self.job(),
                    commit,
                    node: None,
                }
            }
            Step::Check if facts.check_failed.is_some() => {
                let commit = self.commit("r");
                self.git_head = Some(commit.clone());
                Event::CheckRepaired {
                    job: self.job(),
                    commit,
                    node: None,
                }
            }
            Step::Check | Step::Push if moved => Event::WorktreeMoved {
                commit: self.git_head.clone().unwrap(),
            },
            // One repair per build or fix round; a head no job made parks.
            Step::Check if self.rng.chance(12) => {
                match facts.repaired || facts.head_job.is_none() {
                    true => park(Step::Check, ParkReason::JobFailed),
                    false => Event::CheckFailed {
                        job: self.job(),
                        commit: head,
                        tests: vec!["store::reads".to_string()],
                        log: "logs/check.log".to_string(),
                        running: None,
                        named: false,
                    },
                }
            }
            Step::Check => Event::Checked {
                job: self.job(),
                commit: head,
                receipt: None,
            },
            Step::Push => Event::Pushed { commit: head },
            // The default pipeline, which this walks, has no command node.
            Step::Command => unreachable!("a command step on the default pipeline"),
            Step::Park => unreachable!("a park step on the default pipeline"),
            Step::OpenPr => Event::PrOpened { pr: PrNumber(5) },
            Step::WaitCi => {
                if facts.rerun.as_ref() == Some(&pushed) {
                    for test in &facts.rerun_tests {
                        let (test, commit) = (test.clone(), pushed.clone());
                        self.push(Event::FlakeSeen {
                            test,
                            commit,
                            host: "ci".to_string(),
                            source: "ci".to_string(),
                            job: None,
                        });
                    }
                }
                Event::CiPassed {
                    commit: pushed,
                    checks: Vec::new(),
                }
            }
            // Main moved since the push: it is merged before any rerun.
            Step::RerunCi if self.rng.chance(15) => {
                let commit = self.commit("m");
                self.git_head = Some(commit.clone());
                Event::MainMergedBeforeRerun {
                    commit,
                    failed: Vec::new(),
                    check_failed: Vec::new(),
                    carried: false,
                }
            }
            Step::RerunCi => {
                let Some(PrRead::Ready(snapshot)) = pr else {
                    return;
                };
                let failed = snapshot
                    .checks
                    .iter()
                    .filter(|check| check.state == CheckState::Failed);
                let runs = failed
                    .filter_map(|check| check.run)
                    .map(|run| RunAttempt {
                        run: run.run,
                        attempt: run.attempt + 1,
                    })
                    .collect();
                Event::RerunRequested {
                    checks: Vec::new(),
                    commit: pushed,
                    tests: vec!["flaky::test".to_string()],
                    runs,
                }
            }
            // A conflicting merge goes to a fix job once per ticket; the
            // job finishes it, or the repair parks.
            Step::MergeMain if facts.merge_repair.is_some() => match self.rng.chance(75) {
                true => {
                    let commit = self.commit("r");
                    self.git_head = Some(commit.clone());
                    let repair = facts.merge_repair.clone().unwrap();
                    let job = self.job();
                    self.push(Event::MergeRepaired {
                        job,
                        commit: commit.clone(),
                        main: repair.main,
                        files: repair.files.clone(),
                    });
                    Event::MergeResolved {
                        commit,
                        conflicted: repair.files.clone(),
                        differs: repair.files,
                        added: 0,
                        dropped: 0,
                        full: self.rng.chance(4).then_some(Full::Added),
                        skipped: None,
                        merge_commit: None,
                        follow_ups: Vec::new(),
                    }
                }
                false => park(yard_next_step(facts), ParkReason::MergeConflict),
            },
            Step::MergeMain if self.rng.chance(10) => Event::MergeRepairStarted {
                main: sha("main1"),
                files: vec!["src/lib.rs".to_string()],
                after_job: None,
                failed: Vec::new(),
                check_failed: Vec::new(),
            },
            Step::MergeMain => {
                let commit = self.commit("m");
                self.git_head = Some(commit.clone());
                Event::MainMerged {
                    commit,
                    carried: false,
                }
            }
            Step::Review => {
                let kind = match (
                    facts.reviewed.contains(&ReviewKind::Code),
                    facts.reviewed.contains(&ReviewKind::Behaviour),
                ) {
                    (false, _) => ReviewKind::Code,
                    (true, false) => ReviewKind::Behaviour,
                    (true, true) => ReviewKind::Merge,
                };
                let findings = (0..self.rng.pick(&[0, 0, 1, 2]))
                    .map(|_| self.finding())
                    .collect();
                Event::Reviewed {
                    node: None,
                    job: self.job(),
                    review: ReviewId(self.jobs),
                    commit: head,
                    findings,
                    kind,
                    causes: Vec::new(),
                }
            }
            Step::Fix => {
                let commit = match self.rng.chance(80) {
                    true => self.commit("f"),
                    false => head,
                };
                self.git_head = Some(commit.clone());
                // The fix is sent the open findings not held for surveyor.
                let findings = facts.open_findings.iter().copied();
                let findings = findings.filter(|id| !facts.surveyor.contains(id));
                Event::Fixed {
                    job: self.job(),
                    commit,
                    round: facts.fixes + 1,
                    report: Some("logs/fix.log".to_string()),
                    findings: findings.collect(),
                    unclaimed: Vec::new(),
                    claims: Vec::new(),
                    evidence_notes: Vec::new(),
                    node: None,
                }
            }
            Step::Verify => {
                let mut open: Vec<FindingId> = Vec::new();
                for id in &facts.open_findings {
                    if self.rng.chance(35) {
                        open.push(*id);
                    }
                }
                let surveyor = open.iter().copied().filter(|_| self.rng.chance(20));
                let surveyor = surveyor.collect::<Vec<_>>();
                if self.rng.chance(10) {
                    open.push(self.finding());
                }
                Event::Verified {
                    unquoted: Vec::new(),
                    node: None,
                    warning: None,
                    reading: None,
                    job: self.job(),
                    commit: head,
                    open,
                    surveyor,
                    causes: Default::default(),
                    failed: Vec::new(),
                    refused: Vec::new(),
                    unsent: Vec::new(),
                }
            }
            // GitHub refuses a merge now and then (405): the step is tried
            // again, up to the cap.
            Step::Merge if self.rng.chance(10) => Event::MergeRefused {
                commit: pushed,
                message: "Base branch was modified".to_string(),
                count: facts.merge_refusals + 1,
            },
            Step::Merge => Event::Merged {
                pr: facts.pr.unwrap_or(PrNumber(5)),
                commit: sha("merge"),
            },
            Step::AfterMerge => match () {
                _ if !facts.merged && !facts.pr_closed && facts.pr.is_some() => {
                    Event::PrClosed { pr: PrNumber(5) }
                }
                _ if !facts.noted => Event::ResolutionNoted {
                    issue: IssueNumber(9),
                },
                _ if !facts.issue_closed => Event::IssueClosed {
                    issue: IssueNumber(9),
                },
                _ if !facts.worktree_removed => Event::WorktreeRemoved {
                    path: worktree().path,
                },
                _ if !facts.branch_deleted => Event::BranchDeleted {
                    branch: worktree().branch,
                },
                _ => Event::AfterMerge {
                    unblocked: vec![TicketId(2)],
                },
            },
        };
        self.push(event);
    }
}

/// The step a park after a conflict names: the CI wait, or the merge once CI
/// passed on the head.
fn yard_next_step(facts: &Facts) -> Step {
    match facts.ci_passed == facts.head {
        true => Step::Merge,
        false => Step::WaitCi,
    }
}

/// Play one ticket from `seed`, calling `check` with the record and the PR
/// read after every event. Stops at the first check that returns false.
fn play_ticket(seed: u64, check: &mut Checker) -> Vec<Event> {
    let mut world = World::new(seed);
    let mut after_finish = 0;
    // The record only grows: fold it again only when it has.
    let mut folded = fold_caught(Facts::fold, &[]);
    let mut checked = 0;
    for _ in 0..MAX_PASSES {
        if world.events.len() >= MAX_EVENTS {
            break;
        }
        // A step may append more than one event: check each prefix it made,
        // so the first failure is on the shortest. With nothing new, check
        // the record again under a new PR read.
        let len = world.events.len();
        let mut last = None;
        for n in (checked + 1).min(len)..=len {
            if n != checked {
                folded = fold_caught(Facts::fold, &world.events[..n]);
            }
            let pr = folded.as_ref().ok().and_then(|facts| world.read_pr(facts));
            let position = check(&world.events[..n], &folded, pr.as_ref(), world.kind);
            last = position.map(|position| (position, pr));
            if last.is_none() {
                return world.events[..n].to_vec();
            }
        }
        checked = len;
        let (Some((position, pr)), Ok(facts)) = (last, &folded) else {
            break;
        };
        if position == Position::Finished {
            // Nothing after the close moves a finished ticket.
            after_finish += 1;
            if after_finish > 3 {
                break;
            }
            world.outside(facts);
            continue;
        }
        if world.parked || world.rng.chance(15) {
            world.outside(facts);
            continue;
        }
        match position {
            Position::Run(step) => world.step(step, facts, pr.as_ref()),
            Position::Park(report) => world.push(Event::Parked(report)),
            Position::Wait { .. } | Position::Finished => {}
        }
    }
    world.events
}

/// Any event the store can hold, with payloads from small pools so that
/// commits and findings meet again.
fn any_event(rng: &mut Rng) -> Event {
    let commit = sha(&format!("c{}", rng.below(4)));
    let finding = FindingId(rng.below(4) as i64);
    let job = JobId(rng.below(4) as i64);
    let by = "flywheel".to_string();
    match rng.below(49) {
        0 => Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: worktree(),
        },
        1 => Event::QuestionsAsked {
            job,
            questions: (0..rng.below(2)).map(|n| format!("q{n}")).collect(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        2 => Event::QuestionsAnswered { by },
        3 => Event::Diagnosed {
            job,
            report: "logs/d.log".to_string(),
            verdict: None,
            host_refused: None,
            node: None,
        },
        4 => Event::Built {
            job,
            commit,
            node: None,
        },
        5 => Event::Checked {
            job,
            commit,
            receipt: None,
        },
        6 => Event::CheckFailed {
            job,
            commit,
            tests: vec!["a".to_string()],
            log: "logs/c.log".to_string(),
            running: None,
            named: false,
        },
        7 => Event::CheckRepaired {
            job,
            commit,
            node: None,
        },
        8 => Event::WorktreeMoved { commit },
        9 => Event::Pushed { commit },
        10 => Event::PrOpened { pr: PrNumber(5) },
        11 => Event::CiPassed {
            commit,
            checks: Vec::new(),
        },
        12 => Event::RerunRequested {
            checks: Vec::new(),
            commit,
            tests: vec!["a".to_string()],
            runs: vec![RunAttempt {
                run: rng.below(2) as i64,
                attempt: 2,
            }],
        },
        13 => Event::MainMerged {
            commit,
            carried: false,
        },
        14 => Event::FlakeSeen {
            test: "a".to_string(),
            commit,
            host: "box".to_string(),
            source: "local".to_string(),
            job: None,
        },
        15 => Event::FlakeFiled {
            test: "a".to_string(),
            ticket: TicketId(3),
        },
        16 => Event::HostFiled {
            test: "a".to_string(),
            ticket: TicketId(4),
        },
        17 => Event::FindingFiled {
            finding,
            ticket: TicketId(5),
        },
        18 => Event::Reviewed {
            node: None,
            job,
            review: ReviewId(1),
            commit,
            findings: vec![finding],
            kind: rng.pick(&[ReviewKind::Code, ReviewKind::Behaviour, ReviewKind::Verify]),
            causes: Vec::new(),
        },
        19 => Event::Fixed {
            job,
            commit,
            round: rng.below(8) as u32,
            report: rng.chance(50).then(|| "logs/f.log".to_string()),
            findings: rng.chance(50).then_some(finding).into_iter().collect(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        },
        20 => Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job,
            commit,
            open: vec![finding],
            surveyor: rng.chance(50).then_some(finding).into_iter().collect(),
            causes: Default::default(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        },
        21 => Event::FindingsSettled {
            findings: vec![finding],
            by,
            cause: Some(yard::store::Cause::Disputed),
            ruling: None,
        },
        22 => Event::Merged {
            pr: PrNumber(5),
            commit,
        },
        23 => Event::CloseRequested {
            reason: "split".to_string(),
            by,
        },
        24 => Event::PrClosed { pr: PrNumber(5) },
        25 => Event::ResolutionNoted {
            issue: IssueNumber(9),
        },
        26 => Event::IssueClosed {
            issue: IssueNumber(9),
        },
        27 => Event::WorktreeRemoved {
            path: worktree().path,
        },
        28 => Event::BranchDeleted {
            branch: worktree().branch,
        },
        29 => Event::AfterMerge {
            unblocked: Vec::new(),
        },
        30 => Event::TierRaised {
            to: rng.pick(&[Tier::Small, Tier::Normal, Tier::Deep]),
            paths: Vec::new(),
        },
        31 => Event::JobRetried {
            job,
            kind: JobKind::Fix,
            rule: "refused".to_string(),
            commit: rng.chance(50).then_some(commit),
            may_still_run: None,
            model: None,
            text: None,
            next: None,
        },
        32 => park(
            rng.pick(&[Step::WaitCi, Step::Merge, Step::Fix]),
            rng.pick(&[
                ParkReason::MergeConflict,
                ParkReason::MergeRefused,
                ParkReason::CiFailed,
                ParkReason::JobFailed,
            ]),
        ),
        33 => Event::RoundsAcknowledged { by },
        34 => Event::Unparked {
            by,
            ruling: None,
            findings: Vec::new(),
            not_a_gap: false,
            causes: Default::default(),
            ci_job: None,
            waive_proof: false,
            recheck: false,
            why: None,
            pushed: None,
        },
        35 => Event::MergeRepairStarted {
            main: commit,
            files: vec!["a".to_string()],
            after_job: None,
            failed: Vec::new(),
            check_failed: Vec::new(),
        },
        36 => Event::MergeRepaired {
            job,
            commit,
            main: sha("main1"),
            files: vec!["a".to_string()],
        },
        37 => Event::MainMergedBeforeRerun {
            commit,
            failed: Vec::new(),
            check_failed: vec!["format:src/lib.rs".to_string()],
            carried: false,
        },
        39 => Event::CheckLost {
            job,
            commit,
            token_lost: false,
        },
        40 => Event::HeadAdopted {
            from: sha("c0"),
            commit,
            by: by.clone(),
            note: "adopted".to_string(),
            rewritten: false,
            abandoned: None,
        },
        41 => Event::JobStopped {
            job,
            by,
            why: None,
            head: None,
            uncommitted: Vec::new(),
        },
        44 => Event::MergeResolved {
            commit,
            conflicted: vec!["a".to_string()],
            differs: vec!["a".to_string()],
            added: 0,
            dropped: 0,
            full: None,
            skipped: None,
            merge_commit: None,
            follow_ups: Vec::new(),
        },
        38 => Event::MergeRefused {
            commit,
            message: "Base branch was modified".to_string(),
            count: rng.below(6) as u32,
        },
        45 => Event::MergeSent {
            pr: PrNumber(1),
            head: commit,
        },
        46 => Event::MergeAnswered {
            pr: PrNumber(1),
            head: commit,
        },
        47 => Event::MergeHeadMoving {
            pr: PrNumber(1),
            head: commit,
        },
        48 => Event::MergeHeadMoved {
            pr: PrNumber(1),
            from: commit,
            commit: sha(&format!("c{}", rng.below(4))),
        },
        _ => Event::Other {
            name: "board.posted".to_string(),
            payload: json!({ "thread": rng.below(2) }),
        },
    }
}

/// Play any events at all, with any PR read the realistic generator makes.
fn play_noise(seed: u64, check: &mut Checker) -> Vec<Event> {
    let mut world = World::new(seed);
    let length = world.rng.below(MAX_EVENTS as u64);
    for _ in 0..length {
        let event = any_event(&mut world.rng);
        world.events.push(event);
        let folded = fold_caught(Facts::fold, &world.events);
        let pr = folded.as_ref().ok().and_then(|facts| world.read_pr(facts));
        if check(&world.events, &folded, pr.as_ref(), world.kind).is_none() {
            break;
        }
    }
    world.events
}

// ---------------------------------------------------------------------------
// The tests

#[test]
fn random_tickets_hold_every_invariant() {
    run(ALL, true, play_ticket);
}

/// Sequences no conductor writes: only the invariants that hold for any
/// record, and the store round trip, which covers every event this way.
#[test]
fn random_records_never_panic_stay_terminal_and_read_back_the_same() {
    run(&[NEVER_PANICS, AFTER_MERGE_IS_TERMINAL], true, play_noise);
}

// Each invariant fails on a hand-written bad state: a mutant of the fold, or
// a record built to break it.

fn claimed() -> Event {
    Event::Claimed {
        holder: "lane-a".to_string(),
        worktree: worktree(),
    }
}

/// Built at `c1`, checked, pushed, the PR open and CI green, both reviews
/// read `c1` and left `findings` open.
fn reviewed(findings: &[i64]) -> Vec<Event> {
    let commit = sha("c1");
    let review = |kind, findings: &[i64]| Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: commit.clone(),
        findings: findings.iter().copied().map(FindingId).collect(),
        kind,
        causes: Vec::new(),
    };
    vec![
        claimed(),
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(2),
            commit: commit.clone(),
            node: None,
        },
        Event::Checked {
            job: JobId(2),
            commit: commit.clone(),
            receipt: None,
        },
        Event::Pushed {
            commit: commit.clone(),
        },
        Event::PrOpened { pr: PrNumber(5) },
        Event::CiPassed {
            commit: commit.clone(),
            checks: Vec::new(),
        },
        review(ReviewKind::Code, findings),
        review(ReviewKind::Behaviour, &[]),
    ]
}

/// Check, push and green CI on `commit`.
fn shipped(commit: &str) -> Vec<Event> {
    vec![
        Event::Checked {
            job: JobId(4),
            commit: sha(commit),
            receipt: None,
        },
        Event::Pushed {
            commit: sha(commit),
        },
        Event::CiPassed {
            commit: sha(commit),
            checks: Vec::new(),
        },
    ]
}

fn green(head: &str) -> PrRead {
    PrRead::Ready(PrSnapshot {
        head: sha(head),
        state: PrState::Open,
        checks: vec![Check {
            name: "ci".to_string(),
            state: CheckState::Passed,
            run: None,
            queued: false,
            platform: None,
            conclusion: CheckState::Passed.conclusion(),
        }],
        mergeable: Mergeable::Mergeable,
        behind: false,
        draft: false,
        merge_commit: None,
    })
}

fn always_merge(_: TicketKind, _: &[Event], _: &Facts, _: Option<&PrRead>) -> Derived {
    Derived {
        position: Position::Run(Step::Merge),
        rounds: Rounds::during(0),
    }
}

fn holds(invariant: &Invariant, derive: Derive, events: &[Event], pr: Option<&PrRead>) -> bool {
    let facts = Ok(Facts::fold(events));
    let case = Case::new(derive, TicketKind::Task, events, &facts, pr);
    check(std::slice::from_ref(invariant), &case).is_ok()
}

#[test]
fn the_panic_check_fails_on_a_fold_that_panics() {
    let events = reviewed(&[]);
    assert!(holds(&NEVER_PANICS, the_fold, &events, None));
    assert!(!holds(
        &NEVER_PANICS,
        |_, _, _, _| panic!("a mutant fold"),
        &events,
        None
    ));
}

#[test]
fn the_open_finding_check_fails_on_a_fold_that_merges_past_one() {
    let events = reviewed(&[1]);
    let pr = green("c1");
    assert!(holds(
        &OPEN_FINDING_NEVER_MERGES,
        the_fold,
        &events,
        Some(&pr)
    ));
    assert!(!holds(
        &OPEN_FINDING_NEVER_MERGES,
        always_merge,
        &events,
        Some(&pr)
    ));
}

#[test]
fn the_ci_check_fails_on_a_merge_before_ci_on_the_fixed_head() {
    // A fix at f1, checked and pushed; its CI has not passed and no verify read it.
    let mut events = reviewed(&[1]);
    events.push(Event::Fixed {
        job: JobId(5),
        commit: sha("f1"),
        round: 1,
        report: None,
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    events.extend(shipped("f1").into_iter().take(2));
    let pr = green("f1");
    assert!(holds(
        &MERGE_NEEDS_CI_ON_THE_READ_HEAD,
        the_fold,
        &events,
        Some(&pr)
    ));
    assert!(!holds(
        &MERGE_NEEDS_CI_ON_THE_READ_HEAD,
        always_merge,
        &events,
        Some(&pr)
    ));

    // A verify read f1 but CI on f1 never passed.
    events.push(Event::Verified {
        unquoted: Vec::new(),
        node: None,
        warning: None,
        reading: None,
        job: JobId(6),
        commit: sha("f1"),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    });
    assert!(!holds(
        &MERGE_NEEDS_CI_ON_THE_READ_HEAD,
        always_merge,
        &events,
        Some(&pr)
    ));
}

#[test]
fn the_park_check_fails_on_a_fold_that_runs_past_its_own_park() {
    let mut events = vec![
        claimed(),
        Event::QuestionsAsked {
            job: JobId(1),
            questions: vec!["Which flag name?".to_string()],
            description: Default::default(),
            warning: None,
            node: None,
        },
    ];
    let Position::Park(report) = position(TicketKind::Task.into(), &events, None).position else {
        panic!("questions park");
    };
    events.push(Event::Parked(report));
    let runs_past_a_park: Derive = |kind, events, facts, pr| match events.last() {
        Some(Event::Parked(_)) => Derived {
            position: Position::Run(Step::Build),
            rounds: Rounds::during(0),
        },
        _ => the_fold(kind, events, facts, pr),
    };
    assert!(holds(&A_PARK_HOLDS, the_fold, &events, None));
    assert!(!holds(&A_PARK_HOLDS, runs_past_a_park, &events, None));

    // An event that releases nothing, after the park: the park still holds.
    events.push(Event::Other {
        name: "board.posted".to_string(),
        payload: json!({ "thread": 1 }),
    });
    let runs_past_a_post: Derive = |kind, events, facts, pr| match events.last() {
        Some(Event::Other { .. }) => Derived {
            position: Position::Run(Step::Build),
            rounds: Rounds::during(0),
        },
        _ => the_fold(kind, events, facts, pr),
    };
    assert!(holds(&A_PARK_HOLDS, the_fold, &events, None));
    assert!(!holds(&A_PARK_HOLDS, runs_past_a_post, &events, None));

    // The answer releases it.
    events.push(Event::QuestionsAnswered {
        by: "surveyor".to_string(),
    });
    assert!(holds(&A_PARK_HOLDS, runs_past_a_post, &events, None));
}

#[test]
fn a_job_failure_park_is_held_by_the_dispatcher_not_the_fold() {
    let mut events = reviewed(&[1]);
    events.push(park(Step::Fix, ParkReason::JobFailed));
    // The fold does not own this park: a fold that runs past it passes the
    // owned-park check, and the dispatcher holds it.
    let runs_past: Derive = |_, _, _, _| Derived {
        position: Position::Run(Step::Fix),
        rounds: Rounds::during(0),
    };
    assert!(holds(&AN_OWNED_PARK_HOLDS, runs_past, &events, None));
    assert!(holds(
        &THE_DISPATCHER_HOLDS_EVERY_PARK,
        the_fold,
        &events,
        None
    ));
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert!(holds(
        &THE_DISPATCHER_HOLDS_EVERY_PARK,
        the_fold,
        &events,
        None
    ));
}

#[test]
fn the_owned_park_check_fails_on_a_fold_that_resets_the_count_at_the_park() {
    let mut events = reviewed(&[]);
    for count in 1..=5 {
        events.push(Event::MergeRefused {
            commit: sha("c1"),
            message: "Base branch was modified".to_string(),
            count,
        });
    }
    let Position::Park(report) = position(TicketKind::Task.into(), &events, None).position else {
        panic!("five refusals park");
    };
    assert_eq!(report.reason, ParkReason::MergeRefused);
    events.push(Event::Parked(report));
    // A mutant that starts the count again at the park, not at its unpark.
    let resets_at_the_park: Derive = |kind, events, facts, pr| {
        let mut facts = facts.clone();
        if events.iter().any(|event| matches!(event, Event::Parked(_))) {
            facts.merge_refusals = 0;
        }
        place(kind.into(), &facts, pr)
    };
    assert!(holds(&AN_OWNED_PARK_HOLDS, the_fold, &events, None));
    assert!(!holds(
        &AN_OWNED_PARK_HOLDS,
        resets_at_the_park,
        &events,
        None
    ));
    // A settle releases nothing the fold owns.
    events.push(Event::FindingsSettled {
        findings: Vec::new(),
        by: "surveyor".to_string(),
        cause: Some(yard::store::Cause::Disputed),
        ruling: None,
    });
    assert!(holds(&AN_OWNED_PARK_HOLDS, the_fold, &events, None));
    assert!(!holds(
        &AN_OWNED_PARK_HOLDS,
        resets_at_the_park,
        &events,
        None
    ));
    // The unpark does.
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert!(holds(
        &AN_OWNED_PARK_HOLDS,
        resets_at_the_park,
        &events,
        None
    ));
}

#[test]
fn the_panic_check_fails_on_a_fold_of_the_record_that_panics() {
    let events = reviewed(&[]);
    let folded = fold_caught(|_| panic!("a mutant fold of the record"), &events);
    let case = Case::new(the_fold, TicketKind::Task, &events, &folded, None);
    let (name, detail) = check(&[NEVER_PANICS], &case).unwrap_err();
    assert_eq!(name, NEVER_PANICS.name);
    assert!(detail.contains("a mutant fold of the record"), "{detail}");
}

#[test]
fn every_event_a_step_appends_is_checked_on_its_own_prefix() {
    // The question step appends its questions and their park together: the
    // record ending at the questions must be checked too.
    let mut seen = false;
    for seed in 0..500 {
        play_ticket(seed, &mut |events, folded, pr, kind| {
            let questions = |event: &Event| matches!(event, Event::QuestionsAsked { questions, .. } if !questions.is_empty());
            seen |= events.last().is_some_and(questions);
            Case::new(the_fold, kind, events, folded, pr).position.ok()
        });
    }
    assert!(seen, "no prefix ending at questions asked was checked");
}

#[test]
fn the_row_check_fails_on_an_event_that_reads_back_as_another() {
    // A foreign event named like a conductor event reads back as that event.
    let posing = Event::Other {
        name: "push.done".to_string(),
        payload: json!({ "commit": "c1" }),
    };
    let mut checked = HashSet::new();
    assert_eq!(rows_read_back(&reviewed(&[1]), &mut checked), Ok(()));
    let error = rows_read_back(&[claimed(), posing], &mut checked).unwrap_err();
    assert!(error.starts_with("event 2 reads back different"), "{error}");
}

#[test]
fn a_conflict_park_holds_until_its_unpark() {
    // The fold once started the main-merge cap again at the conflict park
    // itself, so the position ran a third merge of main past it (seed 574).
    // There is no cap now: a repair that failed parks, and the park holds.
    let mut events = reviewed(&[]);
    events.extend([
        Event::MergeRepairStarted {
            main: sha("main1"),
            files: vec!["src/lib.rs".to_string()],
            after_job: None,
            failed: Vec::new(),
            check_failed: Vec::new(),
        },
        park(Step::Merge, ParkReason::MergeConflict),
    ]);
    let PrRead::Ready(mut snapshot) = green("c1") else {
        unreachable!()
    };
    snapshot.mergeable = Mergeable::Conflicting;
    let pr = PrRead::Ready(snapshot);
    assert!(holds(&A_PARK_HOLDS, the_fold, &events, Some(&pr)));
    // After its unpark the next conflict is merged, and repaired, again.
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert_eq!(
        position(TicketKind::Task.into(), &events, Some(&pr)).position,
        Position::Run(Step::MergeMain)
    );
}

#[test]
fn the_terminal_check_fails_on_a_fold_that_moves_after_the_close() {
    let mut events = reviewed(&[]);
    events.push(Event::Merged {
        pr: PrNumber(5),
        commit: sha("m1"),
    });
    events.push(Event::AfterMerge {
        unblocked: Vec::new(),
    });
    events.push(Event::Unparked {
        by: "flywheel".to_string(),
        ruling: None,
        findings: Vec::new(),
        not_a_gap: false,
        causes: Default::default(),
        ci_job: None,
        waive_proof: false,
        recheck: false,
        why: None,
        pushed: None,
    });
    assert!(holds(&AFTER_MERGE_IS_TERMINAL, the_fold, &events, None));
    assert!(!holds(
        &AFTER_MERGE_IS_TERMINAL,
        always_merge,
        &events,
        None
    ));
}

#[test]
fn the_unread_head_check_fails_on_a_merge_of_a_commit_by_hand() {
    // After both reviews, someone commits h1 by hand; it is checked, pushed
    // and green, and no review or verify reads it.
    let mut events = reviewed(&[]);
    events.push(Event::WorktreeMoved { commit: sha("h1") });
    events.extend(shipped("h1"));
    let pr = green("h1");
    assert!(!holds(
        &AN_UNREAD_HEAD_NEVER_MERGES,
        always_merge,
        &events,
        Some(&pr)
    ));
    // The fold once merged it (seed 54); now both reviews run on it first.
    assert!(holds(
        &AN_UNREAD_HEAD_NEVER_MERGES,
        the_fold,
        &events,
        Some(&pr)
    ));
    assert!(holds(
        &MERGE_NEEDS_CI_ON_THE_READ_HEAD,
        the_fold,
        &events,
        Some(&pr)
    ));
    // A merge of main on the read head counts as read.
    let mut events = reviewed(&[]);
    events.push(Event::MainMerged {
        commit: sha("m1"),
        carried: false,
    });
    events.extend(shipped("m1"));
    assert!(holds(
        &AN_UNREAD_HEAD_NEVER_MERGES,
        always_merge,
        &events,
        Some(&green("m1"))
    ));
}

#[test]
fn the_round_trip_check_fails_on_a_store_that_drops_a_field() {
    let mut events = reviewed(&[1]);
    events.push(Event::Fixed {
        job: JobId(5),
        commit: sha("f1"),
        round: 1,
        report: Some("logs/fix.log".to_string()),
        findings: Vec::new(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    });
    let mut read = events.clone();
    if let Some(Event::Fixed { report, .. }) = read.last_mut() {
        *report = None;
    }
    assert_eq!(same_fold(&events, &events), Ok(()));
    let error = same_fold(&events, &read).unwrap_err();
    assert!(
        error.contains(&format!("first {} events", events.len())),
        "{error}"
    );
}
