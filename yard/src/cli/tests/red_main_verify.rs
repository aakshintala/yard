//! A verify of a red main's fix may mark a new finding `blocks_main`, as a
//! review may (t-683): it then gets a fix round instead of being deferred.

use super::*;

/// t-683: a verify of a red main's fix is told main is red, and a new
/// finding it marks `blocks_main` gets a fix round of its own instead of
/// being deferred.
#[test]
fn a_verifys_new_finding_that_leaves_main_red_gets_a_fix_round() {
    let world = red_main_fix(
        "red-main-verify-blocks",
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[1],
    );
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        new: vec!["src/b.rs:10: main's test still fails another way".to_string()],
        blocks_main: vec![0],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let started = world.jobs.started();
    let verifies: Vec<&JobSpec> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Verify)
        .collect();
    assert!(
        verifies[0].brief.contains("## Main is red"),
        "{}",
        verifies[0].brief
    );
    assert!(
        verifies[0].brief.contains("blocks_main"),
        "{}",
        verifies[0].brief
    );
    let fixes: Vec<&JobSpec> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    let sent: Vec<FindingId> = fixes[1].findings.iter().map(|f| f.id).collect();
    assert_eq!(sent, [FindingId(3)]);
    let findings = world.store.findings(TicketId(1)).unwrap();
    let states: Vec<_> = findings.iter().map(|f| (f.id.0, f.state)).collect();
    use crate::store::FindingState::{Closed, Deferred};
    assert_eq!(states, [(1, Deferred), (2, Closed), (3, Closed)]);
    assert!(findings[2].blocks_main);
    assert_eq!(findings[2].follow_up, None);
}

/// A job runner that records `form` as the handoff of each verify job as it
/// starts: what `yard job end` does, so the verify's output is read from the
/// form by the conductor, as for a real job. The form closes each finding
/// the verify was sent, and adds `new`.
struct FormVerify<'a> {
    jobs: &'a FakeJobRunner,
    store: &'a Store,
    new: Value,
    sent: std::cell::Cell<bool>,
}

impl JobRunner for FormVerify<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.jobs.start(key, spec)?;
        if spec.kind == JobKind::Verify {
            let job = self
                .store
                .unfinished_jobs(spec.ticket)
                .unwrap()
                .into_iter()
                .find(|job| job.key == key)
                .unwrap();
            let findings: serde_json::Map<String, Value> = spec
                .findings
                .iter()
                .map(|f| (f.id.0.to_string(), json!("closed")))
                .collect();
            // Only the first verify finds the new defect.
            let new = if self.sent.replace(true) {
                json!([])
            } else {
                self.new.clone()
            };
            let form = json!({"findings": findings, "new": new});
            self.store
                .insert_handoff(job.id, spec.ticket, "verify", "done", &form)
                .unwrap();
        }
        Ok(handle)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// Run t-1 to its stop with a verify that submits `new` through its form.
fn drive_form_verify(world: &World, new: Value) -> Output {
    use crate::ports::github::CheckState;
    use crate::types::{CommitSha, PrNumber};
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, JobOutput::None);
    let jobs = FormVerify {
        jobs: &world.jobs,
        store: &world.store,
        new,
        sent: std::cell::Cell::new(false),
    };
    for _ in 0..20 {
        let output = pass(world, &jobs).unwrap();
        if output.code != EXIT_WAIT || output.value["step"] != "wait_ci" {
            return output;
        }
        let events = world.store.events(TicketId(1)).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let opened = events.iter().rev().find(|e| e.name == "open_pr.done");
        let pr = opened.map_or(1, |e| e.payload["pr"].as_i64().unwrap());
        let green = FakeGitHub::snapshot(&commit, CheckState::Passed);
        world.github.set_pr(PrNumber(pr), green).unwrap();
    }
    panic!("the ticket did not stop in twenty passes");
}

fn form_verify_world(name: &str) -> World {
    red_main_fix(
        name,
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[1],
    )
}

/// t-683, through the real verify path: a verify form's new entry marked
/// `blocks_main` gets a fix round of its own.
#[test]
fn a_verify_form_marking_a_new_finding_blocks_main_gets_a_fix_round() {
    let world = form_verify_world("red-main-form-marked");
    let new =
        json!([{"text": "src/b.rs:10: main's test still fails another way", "blocks_main": true}]);
    let done = drive_form_verify(&world, new);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .count();
    assert_eq!(fixes, 2);
    let findings = world.store.findings(TicketId(1)).unwrap();
    assert!(findings[2].blocks_main);
    assert_eq!(findings[2].follow_up, None);
    assert_ne!(findings[2].state, crate::store::FindingState::Deferred);
}

/// The same form without the mark: the new finding is deferred, no second
/// fix round.
#[test]
fn a_verify_form_without_blocks_main_defers_a_new_finding() {
    let world = form_verify_world("red-main-form-unmarked");
    let new = json!(["src/b.rs:10: main's test still fails another way"]);
    let done = drive_form_verify(&world, new);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .count();
    assert_eq!(fixes, 1);
    let findings = world.store.findings(TicketId(1)).unwrap();
    assert!(!findings[2].blocks_main);
    assert_eq!(findings[2].state, crate::store::FindingState::Deferred);
}
