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
        let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
        world.code_host.set_pr(PrNumber(pr), green).unwrap();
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

/// A job runner that settles the first `settles` findings a verify was sent
/// as it starts, then ends the job through `yard job end`'s check, closing
/// each one. With `dies`, the pass that started it then loses its wait once.
struct SettledVerify<'a> {
    jobs: &'a FakeJobRunner,
    store: &'a Store,
    settles: usize,
    dies: std::cell::Cell<bool>,
}

impl JobRunner for SettledVerify<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.jobs.start(key, spec)?;
        if spec.kind == JobKind::Verify {
            let ids: Vec<FindingId> = spec.findings.iter().map(|f| f.id).collect();
            assert_eq!(ids.len(), 2);
            let settled = ids[..self.settles].to_vec();
            let (name, payload) = crate::conductor::Event::FindingsSettled {
                findings: settled.clone(),
                by: "surveyor".to_string(),
                cause: None,
                ruling: None,
            }
            .to_record()
            .unwrap();
            self.store
                .settle_findings(spec.ticket, &settled, &name, &payload)
                .unwrap();
            let closed: serde_json::Map<String, Value> = ids
                .iter()
                .map(|id| (id.0.to_string(), json!("closed")))
                .collect();
            let form = json!({"findings": closed}).to_string();
            self.store
                .end_job_with_form(spec.ticket, Some(key), key, "approved", &form)
                .expect("a verify names the findings it was sent");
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
        let started = self.jobs.started();
        let verify = started
            .last()
            .is_some_and(|spec| spec.kind == JobKind::Verify);
        if verify && self.dies.replace(false) {
            return Err(PortError::Failed {
                port: "jobs",
                message: "the pass died".to_string(),
            });
        }
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// t-1529: findings settled while their verify runs leave it able to record
/// its result.
#[test]
fn a_verify_whose_findings_are_settled_mid_run_records_its_result() {
    drive_settled_verify("verify-settled-mid-run", 2, false);
}

#[test]
fn a_verify_with_one_finding_settled_mid_run_records_its_result() {
    drive_settled_verify("verify-part-settled-mid-run", 1, false);
}

/// The pass that takes the job up reads only the finding still open.
#[test]
fn a_verify_taken_up_after_a_settle_is_read_against_what_it_was_sent() {
    drive_settled_verify("verify-part-settled-taken-up", 1, true);
}

/// A failed start can leave no supervisor, whether or not the runner wrote
/// its order. In either case a retry must be given the first finding list.
struct RetryVerify<'a> {
    jobs: &'a FakeJobRunner,
    store: &'a Store,
    settles: usize,
    original: std::cell::RefCell<Vec<FindingId>>,
}

impl JobRunner for RetryVerify<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if spec.kind == JobKind::Verify {
            let ids: Vec<_> = spec.findings.iter().map(|finding| finding.id).collect();
            if self.original.borrow().is_empty() {
                assert_eq!(ids.len(), 2);
                *self.original.borrow_mut() = ids.clone();
                let (name, payload) = crate::conductor::Event::FindingsSettled {
                    findings: ids[..self.settles].to_vec(),
                    by: "surveyor".to_string(),
                    cause: None,
                    ruling: None,
                }
                .to_record()
                .unwrap();
                self.store
                    .settle_findings(spec.ticket, &ids[..self.settles], &name, &payload)
                    .unwrap();
                return Err(PortError::Failed {
                    port: "jobs",
                    message: "start failed".to_string(),
                });
            }
            assert_eq!(ids, *self.original.borrow());
            if self.settles == 2 {
                assert!(spec.brief.contains("Ignore any section above saying no"));
            }
            let job = self
                .store
                .unfinished_jobs(spec.ticket)
                .unwrap()
                .into_iter()
                .find(|job| job.key == key)
                .unwrap();
            assert_eq!(self.store.job_sent(job.id).unwrap(), Some(ids.clone()));
            let closed: serde_json::Map<String, Value> = ids
                .iter()
                .map(|id| (id.0.to_string(), json!("closed")))
                .collect();
            self.store
                .end_job_with_form(
                    spec.ticket,
                    Some(key),
                    key,
                    "approved",
                    &json!({"findings": closed}).to_string(),
                )
                .unwrap();
        }
        self.jobs.start(key, spec)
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

#[test]
fn a_verify_retried_after_a_failed_start_keeps_its_inputs() {
    drive_retry_verify("verify-retry-inputs", 1);
    drive_retry_verify("verify-retry-all-settled", 2);
}

fn drive_retry_verify(name: &str, settles: usize) {
    let world = red_main_fix(
        name,
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[0, 1],
    );
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, JobOutput::None);
    let jobs = RetryVerify {
        jobs: &world.jobs,
        store: &world.store,
        settles,
        original: std::cell::RefCell::new(Vec::new()),
    };
    for _ in 0..20 {
        let output = match pass(&world, &jobs) {
            Err(_) if !jobs.original.borrow().is_empty() => continue,
            output => output.unwrap(),
        };
        if output.code != EXIT_WAIT || output.value["step"] != "wait_ci" {
            assert_eq!(output.code, EXIT_DONE, "{}", output.text);
            assert_eq!(jobs.original.borrow().len(), 2);
            return;
        }
        use crate::ports::github::CheckState;
        use crate::types::{CommitSha, PrNumber};
        let events = world.store.events(TicketId(1)).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let pr = events
            .iter()
            .rev()
            .find(|e| e.name == "open_pr.done")
            .map_or(1, |e| e.payload["pr"].as_i64().unwrap());
        world
            .code_host
            .set_pr(
                PrNumber(pr),
                FakeCodeHost::snapshot(&commit, CheckState::Passed),
            )
            .unwrap();
    }
    panic!("the ticket did not stop in twenty passes");
}

/// Run a red-main fix to its merge, settling `settles` of its two findings
/// while the verify runs.
fn drive_settled_verify(name: &str, settles: usize, dies: bool) {
    let world = red_main_fix(
        name,
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[0, 1],
    );
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, JobOutput::None);
    let jobs = SettledVerify {
        jobs: &world.jobs,
        store: &world.store,
        settles,
        dies: std::cell::Cell::new(dies),
    };
    for _ in 0..20 {
        let output = match pass(&world, &jobs) {
            // The one pass the runner kills; the next takes the job up.
            Err(_) if dies && !jobs.dies.get() => continue,
            output => output.unwrap(),
        };
        if output.code != EXIT_WAIT || output.value["step"] != "wait_ci" {
            assert_eq!(output.code, EXIT_DONE, "{}", output.text);
            assert!(!jobs.dies.get());
            let findings = world.store.findings(TicketId(1)).unwrap();
            let closed = crate::store::FindingState::Closed;
            assert!(findings.iter().all(|finding| finding.state == closed));
            let verifies = world.jobs.started();
            let verifies = verifies.iter().filter(|spec| spec.kind == JobKind::Verify);
            assert_eq!(verifies.count(), 1);
            return;
        }
        use crate::ports::github::CheckState;
        use crate::types::{CommitSha, PrNumber};
        let events = world.store.events(TicketId(1)).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let opened = events.iter().rev().find(|e| e.name == "open_pr.done");
        let pr = opened.map_or(1, |e| e.payload["pr"].as_i64().unwrap());
        let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
        world.code_host.set_pr(PrNumber(pr), green).unwrap();
    }
    panic!("the ticket did not stop in twenty passes");
}
