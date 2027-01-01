use super::*;
use crate::StoreConfig;
use crate::store::testing::TicketEvents;
use crate::ticket_state::step::ParkReportHints;

use crate::config::EnvironmentHint;
use crate::store::Handoff;

/// Reviews must receive kept-save state from the ticket's actual history,
/// or a refused workflow save stops the ticket before it can be reviewed.
#[test]
fn review_jobs_take_only_the_newest_matching_unpublished_kept_save() {
    use crate::ports::git::fake::FakeGit;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::store::testing::{store, ticket};

    let head = CommitSha("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let cases = [
        (vec![(head.0.as_str(), true)], false, true),
        (
            vec![(head.0.as_str(), true), (head.0.as_str(), false)],
            false,
            false,
        ),
        (vec![(head.0.as_str(), true), (other, true)], false, false),
        (vec![(other, true), (head.0.as_str(), true)], false, true),
        (vec![], false, false),
        (vec![(head.0.as_str(), true)], true, false),
    ];
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        for (saves, published, expected_kept) in &cases {
            let (store, _) = store();
            let ticket = ticket(&store, "review kept save", &[]);
            for (commit, kept) in saves {
                store
                    .append_event(
                        ticket.id,
                        WIP_SAVED,
                        &json!({"commit": commit, "after_job": 1, "kept": kept}),
                    )
                    .unwrap();
            }
            if *published {
                store
                    .append_event(ticket.id, "push.done", &json!({"commit": head.0}))
                    .unwrap();
            }
            let lease = Duration::from_secs(600);
            store.claim(ticket.id, "lane", lease).unwrap();
            let run = store.start_run(ticket.id, "lane").unwrap();
            let jobs = FakeJobRunner::new();
            let git = FakeGit::new();
            let code_host = FakeCodeHost::new();
            let conductor = Conductor {
                store: &store,
                code_host: &code_host,
                jobs: &jobs,
                git: &git,
                holder: "lane".into(),
                host: "lane".into(),
                passes: crate::testing::temp_path("kept-review-pass"),
                repo: ticket.repo.clone(),
                config: Arc::new(crate::conductor::settings::testing::config_leased(
                    &ticket.repo,
                    lease,
                )),
                fresh: None,
                hosts: None,
                others: None,
                retake: None,
                told_main_red: Default::default(),
            };
            let spec = JobSpec {
                ticket: ticket.id,
                ticket_kind: ticket.kind,
                kind,
                edit: false,
                worktree: PathBuf::from("lane"),
                brief: String::new(),
                revision: ticket.revision,
                findings: Vec::new(),
                authors: Vec::new(),
                family_preference: None,
                builder: None,
                tier: Tier::Normal,
                repair: None,
                check_log: None,
                conflict: None,
                merge_review: None,
                activation: None,
                docs: String::new(),
                not_harness: Vec::new(),
                token: None,
                quota: Default::default(),
                models: None,
                head: None,
                slot: None,
                command: None,
                builds: None,
                lane: Default::default(),
                token_limit: None,
                build_only: false,
                failed_first: Vec::new(),
                compare_base: false,
            };
            let step = if kind == JobKind::Verify {
                Step::Verify
            } else {
                Step::Review
            };
            let result = conductor.run_job(step, run, &spec, Some(&head), false);
            let started = jobs.started();
            assert_eq!(
                started.len(),
                1,
                "{kind:?} {saves:?}: completed={}",
                result.is_ok()
            );
            assert_eq!(started[0].head.as_ref(), Some(&head));
            assert_eq!(
                started[0].lane.head_kept, *expected_kept,
                "{kind:?} {saves:?}"
            );
            assert_eq!(
                started[0].lane.head_published, *published,
                "{kind:?} {saves:?}"
            );
        }
    }
}

/// D-506-1 and t-1024: a finding cites the file of its first
/// `<path>:<line>` and that line (or range), else any file name in it, and
/// quotes every backtick, single-quoted or double-quoted span that names no
/// file. A cited line shows as `:<line>` here.
#[test]
fn a_citation_is_the_file_cited_and_the_first_code_quoted() {
    let cite = |text: &str| {
        let (paths, quotes) = citation(text);
        let quotes: Vec<String> = quotes
            .into_iter()
            .map(|cited| match cited {
                Cited::Lines(from, to) if from == to => format!(":{from}"),
                Cited::Lines(from, to) => format!(":{from}-{to}"),
                Cited::Code(code) => code,
            })
            .collect();
        (paths.join("|"), quotes.join("|"))
    };
    let pair = |paths: &str, quotes: &str| (paths.to_string(), quotes.to_string());
    assert_eq!(
        cite("src/widget.rs:12-40: `let n = list[0];` panics on an empty list"),
        pair("src/widget.rs", ":12-40|let n = list[0];")
    );
    assert_eq!(
        cite("`yard/src/config.rs:88`: `test_threads` is refused, see `deny_unknown`"),
        pair("yard/src/config.rs", ":88|test_threads|deny_unknown")
    );
    assert_eq!(
        cite("The check drops `RUST_TEST_THREADS` (src/check.rs:9)."),
        pair("src/check.rs", ":9|RUST_TEST_THREADS")
    );
    assert_eq!(
        cite("src/list.rs:9: the list loses its last item"),
        pair("src/list.rs", ":9")
    );
    // Every quoted span is code to find: a later one is checked too.
    assert_eq!(
        cite("src/widget.rs:4: `parse()` calls `old_call()` without checking it"),
        pair("src/widget.rs", ":4|parse()|old_call()")
    );
    // Single and double quotes quote code too; an apostrophe does not.
    assert_eq!(
        cite("src/widget.rs:4: 'let n = list[0];' panics on an empty list"),
        pair("src/widget.rs", ":4|let n = list[0];")
    );
    assert_eq!(
        cite("src/widget.rs:4: \"let n = list[0];\" panics on the user's list"),
        pair("src/widget.rs", ":4|let n = list[0];")
    );
    assert_eq!(
        cite("src/widget.rs:4: the users' list isn't checked"),
        pair("src/widget.rs", ":4")
    );
    // No line number: the file names in the text, the span that is not one.
    assert_eq!(
        cite("`test_threads` in worker.toml is rejected"),
        pair("worker.toml", "test_threads")
    );
    assert_eq!(
        cite("`src/gone.rs` calls `old_call()` without checking its error."),
        pair("src/gone.rs", "old_call()")
    );
    assert_eq!(
        cite("src/gone.rs leaks a handle; see src/other.rs"),
        pair("src/gone.rs|src/other.rs", "")
    );
    // A column after the line is not a line.
    assert_eq!(
        cite("src/a.rs:42:7: the loop never ends"),
        pair("src/a.rs", ":42")
    );
    // Nothing that reads as a file: nothing to check.
    assert_eq!(
        cite("the widget drops its fourth item, e.g. when full"),
        pair("", "")
    );
}

/// descriptions.md, section 7 and D-444-1: a title yardd files is the
/// verify's when it fits, else `Review finding in <path>`, else the
/// text's own words cut at a word, else one over-long word cut inside;
/// never past `max` characters, never empty, never only `…`.
#[test]
fn a_filed_title_is_the_given_one_else_a_fallback_within_the_limit() {
    let text = "src/widget.rs:12-40: the widget drops its fourth item";
    assert_eq!(
        filed_title(Some("A full widget refuses a fourth item"), text, 80),
        "A full widget refuses a fourth item"
    );
    let long = "é".repeat(81);
    for given in [
        None,
        Some(""),
        Some("   "),
        Some(long.as_str()),
        Some("two\nlines"),
    ] {
        assert_eq!(
            filed_title(given, text, 80),
            "Review finding in src/widget.rs",
            "{given:?}"
        );
    }
    // Exactly at the limit, counted in characters, is taken.
    let fits = "é".repeat(80);
    assert_eq!(filed_title(Some(&fits), text, 80), fits);

    // No `path:line` prefix: the words, cut before the one that would
    // pass `max - 1`, ended with `…`.
    let words = "the widget drops its fourth item when the list is full and nobody notices";
    let title = fallback_title(words, 30);
    assert_eq!(title, "the widget drops its fourth…");
    assert!(title.chars().count() <= 30);
    assert_eq!(fallback_title("short text", 30), "short text");

    // A path too long for `Review finding in <path>`: the finding's own
    // words, without the prefix and its separator.
    let deep = format!(
        "{}/widget.rs:7 — the widget drops its fourth item",
        "d".repeat(80)
    );
    let title = fallback_title(&deep, 80);
    assert_eq!(title, "the widget drops its fourth item");
    let title = fallback_title(&deep, 20);
    assert_eq!(title, "the widget drops…");
    assert!(title.chars().count() <= 20);

    // One over-long token, alone or as a finding that is only a path:
    // cut inside it at `max - 1` and ended with `…`.
    let token = "x".repeat(100);
    let title = fallback_title(&token, 80);
    assert_eq!(title, format!("{}…", "x".repeat(79)));
    assert_eq!(title.chars().count(), 80);
    let only_path = format!("{}:12", "p".repeat(100));
    let title = fallback_title(&only_path, 80);
    assert_eq!(title.chars().count(), 80);
    assert!(title.starts_with("ppp") && title.ends_with('…'), "{title}");

    // Never empty.
    assert_eq!(fallback_title("  ", 80), "Review finding");
}

/// After `--ran` the next job is told a role ran the command, and what
/// it ran, and is told not to run it.
#[test]
fn the_brief_after_a_ran_override_says_a_role_ran_the_command() {
    let found = serde_json::json!({
        "decision": "D-1-1", "command": "git push origin HEAD:yard/t-1",
        "text": "the guard is wrong", "decided_by": "surveyor", "ratified_by": "flywheel",
        "ran": true, "ran_by": "flywheel", "ran_as": "git push origin abc:yard/t-1",
    });
    let brief = override_section(&found);
    assert!(
        brief.contains("    git push origin HEAD:yard/t-1\n"),
        "{brief}"
    );
    assert!(brief.contains("flywheel ran it for you"), "{brief}");
    assert!(
        brief.contains("    git push origin abc:yard/t-1\n"),
        "{brief}"
    );
    assert!(brief.contains("Do not run that command"), "{brief}");
    assert!(!brief.contains("Run that command once"), "{brief}");
}

/// parks.md P2: the checks-wait clock starts at the step that began the
/// wait. Reviews that took 61 minutes after the push do not make the
/// first wait on a new pending check late, and a note or a queue
/// sighting during the wait does not restart it.
#[test]
fn the_checks_wait_runs_from_the_step_before_it_not_from_the_push() {
    let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
        seq,
        ticket: TicketId(1),
        name: name.to_string(),
        payload: serde_json::json!({}),
        at: Timestamp(minute * 60_000),
    };
    let minute = |at: Option<Timestamp>| at.map(|at| at.0 / 60_000);
    let rows = [
        row(1, "push.done", 0),
        row(2, "open_pr.done", 1),
        row(3, "review.done", 61),
    ];
    assert_eq!(minute(wait_since(&rows)), Some(61));
    let rows = [
        row(1, "push.done", 0),
        row(2, "review.done", 61),
        row(3, "ci.queued_seen", 62),
        row(4, "ticket.edited", 63),
        row(5, "park.moved", 64),
    ];
    assert_eq!(minute(wait_since(&rows)), Some(61));
    assert_eq!(wait_since(&[]), None);
}

/// t-293: a head pushed 70 minutes before its PR opens is not
/// `ci_missing` when the PR opens; the window runs from the opening.
#[test]
fn the_ci_missing_window_runs_from_the_pr_opening_not_the_push() {
    let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
        seq,
        ticket: TicketId(1),
        name: name.to_string(),
        payload: serde_json::json!({ "commit": "ce9d75bd" }),
        at: Timestamp(minute * 60_000),
    };
    let commit = CommitSha("ce9d75bd".to_string());
    let window = Duration::from_secs(30 * 60);
    let at = |minute: i64| Timestamp(minute * 60_000);
    let rows = [
        row(1, "push.done", 0),
        row(2, UNPARKED, 0),
        row(3, "open_pr.done", 70),
    ];
    assert!(ci_missing_report(&rows, at(70), &commit, window, Step::WaitCi).is_none());
    assert!(ci_missing_report(&rows, at(100), &commit, window, Step::WaitCi).is_none());
    let report = ci_missing_report(&rows, at(101), &commit, window, Step::WaitCi).expect("parks");
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert!(report.seen.contains("in 31 minutes"), "{}", report.seen);
}

/// t-991: the end of an overlap wait starts the `ci_missing` window again,
/// so a ticket that waited past the window is not parked the moment its
/// wait ends.
#[test]
fn the_ci_missing_window_runs_from_the_end_of_an_overlap_wait() {
    let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
        seq,
        ticket: TicketId(1),
        name: name.to_string(),
        payload: serde_json::json!({ "commit": "ce9d75bd" }),
        at: Timestamp(minute * 60_000),
    };
    let commit = CommitSha("ce9d75bd".to_string());
    let window = Duration::from_secs(30 * 60);
    let at = |minute: i64| Timestamp(minute * 60_000);
    let rows = [
        row(1, "push.done", 0),
        row(2, "open_pr.done", 0),
        row(3, "merge.overlap_wait", 5),
        row(4, "merge.overlap_done", 120),
    ];
    assert!(ci_missing_report(&rows, at(150), &commit, window, Step::WaitCi).is_none());
    assert!(ci_missing_report(&rows, at(151), &commit, window, Step::WaitCi).is_some());
}

/// worker.md 6b: a hold of `yardd`'s names its limit in the wait, a
/// full job cap and a red main among them; GitHub's limit names none.
#[test]
fn a_hold_of_yardds_names_its_limit_in_the_wait() {
    use crate::ports::HeldBy;
    let wait = Duration::from_secs(60);
    let job_cap = HeldBy::JobCap {
        ahead: None,
        placed: true,
        host: "mac".to_string(),
    };
    assert_eq!(
        limited("yardd", wait, job_cap.clone()),
        Wait::Held(wait, job_cap)
    );
    assert_eq!(
        limited("yardd", wait, HeldBy::MainRed),
        Wait::Held(wait, HeldBy::MainRed)
    );
    assert_eq!(
        limited("github", wait, HeldBy::Port),
        Wait::RateLimited(wait)
    );
}

/// worker.md 6b: a checks wait is `ci_queued` from the sighting of a
/// queued check on the pass's head, in this visit to the step, until it
/// is seen gone. One from an earlier visit (before a rerun) or an
/// earlier head does not count.
#[test]
fn a_checks_wait_is_queued_only_by_a_sighting_on_this_head_and_visit() {
    let row = |seq: i64, name: &str, payload: serde_json::Value| crate::store::EventRow {
        seq,
        ticket: TicketId(1),
        name: name.to_string(),
        payload,
        at: Timestamp(seq * 60_000),
    };
    let pushed = |commit: &str| serde_json::json!({ "commit": commit });
    let head = |commit: &str| serde_json::json!({ "head": commit });
    let queued = |rows: &[crate::store::EventRow], head: &str| queue_sighting(rows, head).is_some();
    let mut rows = vec![row(1, "push.done", pushed("c1"))];
    assert!(!queued(&rows, "c1"), "before the sighting it is ci");
    rows.push(row(2, "ci.queued_seen", head("c1")));
    assert!(queued(&rows, "c1"));
    rows.push(row(3, "ci.queued_gone", head("c1")));
    assert!(!queued(&rows, "c1"), "after the check left the queue");

    let earlier_visit = [
        row(1, "push.done", pushed("c1")),
        row(2, "ci.queued_seen", head("c1")),
        row(3, "wait_ci.rerun", serde_json::json!({})),
    ];
    assert!(!queued(&earlier_visit, "c1"));

    let earlier_head = [
        row(1, "push.done", pushed("c1")),
        row(2, "ci.queued_seen", head("c1")),
        row(3, "push.done", pushed("c2")),
    ];
    assert!(!queued(&earlier_head, "c2"));
}

/// An event that is no step of the ticket's own work starts no wait: a
/// tier set at minute 59, a rounds acknowledgement, a spend stop or a
/// queue sighting leaves the clock where the push put it.
#[test]
fn a_record_that_is_no_step_does_not_restart_the_checks_wait() {
    let row = |seq: i64, name: &str, minute: i64| crate::store::EventRow {
        seq,
        ticket: TicketId(1),
        name: name.to_string(),
        payload: serde_json::json!({}),
        at: Timestamp(minute * 60_000),
    };
    let mut rows = vec![row(1, "push.done", 0), row(2, "open_pr.done", 1)];
    for (seq, name) in [
        "tier.set",
        "rounds.acknowledged",
        "spend.stopped",
        "job.started",
        "flake.seen",
        "finding.evidence",
        "ticket.fixes_main",
    ]
    .into_iter()
    .enumerate()
    {
        rows.push(row(seq as i64 + 3, name, 59));
    }
    assert_eq!(wait_since(&rows).map(|at| at.0 / 60_000), Some(1));
    // A rerun is a step.
    rows.push(row(20, "wait_ci.rerun", 62));
    assert_eq!(wait_since(&rows).map(|at| at.0 / 60_000), Some(62));
}

#[test]
fn a_report_cut_inside_a_utf8_character_still_reaches_the_build_brief() {
    let path = crate::testing::temp_path("report");
    // The tail of `é`, then the report.
    std::fs::write(&path, b"\xa9 the cause is the widget\n").unwrap();
    let facts = Facts {
        diagnosis: Some(path.display().to_string()),
        ..Facts::default()
    };
    let brief = with_diagnosis("Fix it".to_string(), &facts, None, false);
    let _ = std::fs::remove_file(&path);
    assert!(brief.contains("the cause is the widget"), "{brief}");
}

#[test]
fn a_park_gets_the_matching_hints_in_config_order_once() {
    let hint = |pattern: &str, hint: &str| EnvironmentHint {
        pattern: pattern.to_string(),
        hint: hint.to_string(),
    };
    let hints = [
        hint("from_session", "run it with FIBER_NO_SESSION=1"),
        hint("FROM_SESSION", "not matched: the pattern is case-sensitive"),
        hint("disk", "free space under /tmp"),
        hint("disk", "free space under /tmp"),
    ];
    let park = |seen: &str| ParkReport {
        step: Step::Build,
        reason: ParkReason::JobFailed,
        seen: seen.to_string(),
        logs: Vec::new(),
    };
    let seen = "the test refuses from_session on a full disk";
    assert_eq!(
        park(seen).with_hints(&hints).seen,
        format!("{seen}\nrun it with FIBER_NO_SESSION=1\nfree space under /tmp")
    );
    // A park whose text matches no pattern is left as it is.
    let other = park("the check failed");
    assert_eq!(other.clone().with_hints(&hints), other);
    // Only the text as recorded is matched, not a hint's words: the
    // second pattern is only in the first hint.
    let chained = [
        hint("from_session", "the disk is fine"),
        hint("disk", "not matched: only in another hint"),
    ];
    assert_eq!(
        park("from_session").with_hints(&chained).seen,
        "from_session\nthe disk is fine"
    );
    // A last line of the original text that equals a hint stays: it is
    // not taken for a hint already added, and the pattern in it matches.
    let log = "build refused\nfrom_session";
    let same = [hint("from_session", "from_session")];
    assert_eq!(
        park(log).with_hints(&same).seen,
        "build refused\nfrom_session\nfrom_session"
    );
    let unmatched = [hint("no such text", "free disk space")];
    let log = "the log ends\nfree disk space";
    assert_eq!(park(log).with_hints(&unmatched).seen, log);
}

/// A process spawned while a pass holds its lock has a copy of the lock
/// file until its exec closes it. The pass ending still frees the lock.
/// F-1239, F-1240: the retries a job inherits are those of the chain of
/// jobs before it that each ended with a retry; a job that ended
/// otherwise starts the chain over.
#[test]
fn a_retry_chain_ends_at_the_job_that_ended_with_no_retry() {
    let job = |id: i64, run: i64, kind: JobKind, model: &str| crate::store::Job {
        id: JobId(id),
        run: RunId(run),
        kind,
        key: format!("k{id}"),
        handle: None,
        state: None,
        log: None,
        tokens: None,
        usage: Default::default(),
        model: Some(model.to_string()),
        family: None,
        provider: None,
        tier: None,
        commit: None,
        started_at: Timestamp(0),
        ended_at: None,
    };
    let retried = |rules: &[(i64, &str)]| -> std::collections::BTreeMap<JobId, String> {
        rules
            .iter()
            .map(|(id, rule)| (JobId(*id), rule.to_string()))
            .collect()
    };
    let fix = JobKind::Fix;
    let jobs = vec![
        job(1, 1, fix, "a"),
        job(2, 1, fix, "b"),
        job(3, 1, fix, "c"),
        job(4, 1, JobKind::Verify, "v"),
    ];
    // `a` hit a limit, but the newest fix, `c`, ended with no retry: the
    // next fix is a new job and inherits nothing.
    let none = retry_chain_of(jobs.clone(), &retried(&[(1, QUOTA)]), RunId(1), fix);
    assert_eq!(none, (Default::default(), None));
    // `b` hit a limit after `a` did: `c` is the retry of both.
    let both = retry_chain_of(
        jobs.clone(),
        &retried(&[(1, QUOTA), (2, QUOTA), (3, QUOTA)]),
        RunId(1),
        fix,
    );
    assert_eq!(both.0.into_iter().collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(both.1, None);
    // A refusal after a limit: the retry stays on the refused entry and
    // still leaves the one that hit its limit tried.
    let refused = retry_chain_of(
        jobs.clone(),
        &retried(&[(2, QUOTA), (3, "hub_rejected_prompt")]),
        RunId(1),
        fix,
    );
    assert_eq!(refused.0.into_iter().collect::<Vec<_>>(), ["b"]);
    assert_eq!(refused.1.as_deref(), Some("c"));
    // Another run's jobs are no part of it.
    let later = retry_chain_of(jobs, &retried(&[(2, QUOTA)]), RunId(2), fix);
    assert_eq!(later, (Default::default(), None));
}

#[test]
fn a_failed_job_never_reached_a_model_when_its_first_line_is_a_hub_refusal() {
    let refused = "\n  hub rejected prompt: too long\nmore";
    assert_eq!(
        never_reached_model(JobState::Failed, refused),
        Some("hub_rejected_prompt")
    );
    assert_eq!(never_reached_model(JobState::Succeeded, refused), None);
    let later = "the model said\nhub rejected prompt: no";
    assert_eq!(never_reached_model(JobState::Failed, later), None);
    assert_eq!(never_reached_model(JobState::Failed, ""), None);
}

#[test]
fn a_hub_refusing_the_resumed_models_switch_is_a_refused_session() {
    let errors = "hub rejected model: invalid_arguments: `codex/gpt-6-luna` is this session's reviewer model; set `reviewer.model` to another model first.";
    assert!(session_refused(errors));
}

#[test]
fn grok_finding_no_session_to_resume_is_a_refused_session() {
    let errors =
        "Error: No session found with ID: 3d81548b-4aa9-4d56-85a2-b4d5d9737e27. Sessions saved";
    assert!(session_refused(errors));
}

#[test]
fn a_pass_lock_is_free_once_dropped_though_a_copy_of_its_file_is_open() {
    let dir = crate::testing::temp_path("passes");
    let id = TicketId(1);
    let held = lock_pass(&dir, id).unwrap().unwrap();
    let copy = held.0.try_clone().unwrap();
    assert!(lock_pass(&dir, id).unwrap().is_none());

    drop(held);

    assert!(lock_pass(&dir, id).unwrap().is_some());
    drop(copy);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_lanes_amendments_carry_ticket_decision_posts_and_not_a_replaced_one() {
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, NewReach, PostKind};
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let post = |body: &str| NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("flywheel".to_string()),
        kind: PostKind::Decision,
        ticket: Some(id),
        reply_to: None,
        body: body.to_string(),
    };
    assert_eq!(amendments(&store, id).unwrap(), "None.\n");
    let first = store.new_post(&post("Use the old crate.")).unwrap();
    store
        .new_post_reaching(
            &post("Use the new crate."),
            Some(&NewReach {
                replaces: Some(first.id),
                ..NewReach::default()
            }),
        )
        .unwrap();
    let text = amendments(&store, id).unwrap();
    assert!(text.contains("Use the new crate."), "{text}");
    assert!(!text.contains("old crate"), "{text}");
}

/// roles.md section 2b (R19): a major `repo` decision is in no lane's
/// Amendments until its ratifier ratifies it, and the decision it
/// replaces is until then; an objected one is in none, and a minor one,
/// for the ticket or the repo, is in them from the moment it is recorded.
#[test]
fn a_major_repo_decision_reaches_the_amendments_only_once_ratified() {
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, NewReach, PostKind, ReachKind};
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let post = |sender: &str, kind: PostKind, reply_to: Option<i64>, body: &str| NewPost {
        sender: sender.to_string(),
        addressee: (kind == PostKind::Decision).then(|| "flywheel".to_string()),
        kind,
        ticket: Some(id),
        reply_to,
        body: body.to_string(),
    };
    let repo = |replaces: Option<i64>| NewReach {
        reach: Some(ReachKind::Repo),
        doc: Some("docs/contracts.md".to_string()),
        replaces,
        repos: vec!["example/widgets".to_string()],
        major: true,
        ..NewReach::default()
    };
    let ratify = |decision: i64| {
        let body = format!("RATIFIED {decision}");
        store
            .new_post(&post("flywheel", PostKind::Post, Some(decision), &body))
            .unwrap();
    };
    let decide = |body: &str, replaces: Option<i64>| {
        store
            .new_post_with(
                &post("surveyor", PostKind::Decision, None, body),
                &[],
                (None, None),
                Some(&repo(replaces)),
            )
            .unwrap()
            .id
    };
    let old = decide("Crates never depend on the CLI.", None);
    assert_eq!(amendments(&store, id).unwrap(), "None.\n");
    ratify(old);
    assert!(
        amendments(&store, id)
            .unwrap()
            .contains("never depend on the CLI")
    );
    let new = decide("Only the core crate may depend on the CLI.", Some(old));
    let text = amendments(&store, id).unwrap();
    assert!(text.contains("never depend on the CLI"), "{text}");
    assert!(!text.contains("Only the core crate"), "{text}");
    ratify(new);
    let text = amendments(&store, id).unwrap();
    assert!(!text.contains("never depend on the CLI"), "{text}");
    assert!(text.contains("Only the core crate"), "{text}");
    let objected = decide("No crate may depend on the CLI.", None);
    let body = format!("OBJECTION {objected}\nToo wide.");
    store
        .new_post(&post("switchyard", PostKind::Post, Some(objected), &body))
        .unwrap();
    assert!(!amendments(&store, id).unwrap().contains("No crate may"));
    let minor = store
        .new_post_headed(
            &post("surveyor", PostKind::Decision, None, "One more round."),
            &[],
            "Rule",
        )
        .unwrap();
    assert!(amendments(&store, id).unwrap().contains("One more round."));
    let body = format!("OBJECTION {}", minor.id);
    store
        .new_post(&post("switchyard", PostKind::Post, Some(minor.id), &body))
        .unwrap();
    assert!(amendments(&store, id).unwrap().contains("One more round."));
    // A minor repo rule, to nobody, is in them at once and replaces the
    // one it names.
    let rule = |body: &str, replaces: Option<i64>| {
        let new = NewPost {
            addressee: None,
            ..post("surveyor", PostKind::Decision, None, body)
        };
        let asked = NewReach {
            major: false,
            ..repo(replaces)
        };
        store
            .new_post_with(&new, &[], (None, None), Some(&asked))
            .unwrap()
            .id
    };
    let first = rule("Each crate has a README.", None);
    assert!(amendments(&store, id).unwrap().contains("has a README"));
    rule("Each crate has a changelog.", Some(first));
    let text = amendments(&store, id).unwrap();
    assert!(text.contains("has a changelog"), "{text}");
    assert!(!text.contains("has a README"), "{text}");
}

/// parks.md section 3: `yard note` on a ticket that is not parked goes
/// to the caller, on a parked one to the park's taker; a note replaced
/// by a second is in the next brief once, as the second.
#[test]
fn a_note_replaced_by_a_second_appears_once_in_the_next_brief() {
    use crate::store::testing::{store, ticket};
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let first = store
        .note(id, "surveyor", "Use the old crate.", None)
        .unwrap();
    assert_eq!(first.addressee, "surveyor");
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"reason": "job_failed", "seen": "x"}),
        )
        .unwrap();
    let second = store
        .note(id, "surveyor", "Use the new crate.", Some(first.id))
        .unwrap();
    assert_eq!(second.addressee, "flywheel");
    let text = amendments(&store, id).unwrap();
    assert_eq!(text.matches("crate.").count(), 1, "{text}");
    assert!(text.contains("Use the new crate."), "{text}");
}

/// harness.md section 2: on a host with `send_mid_run` false a decision
/// is answered `ended` without reaching the worker, and the next brief's
/// Amendments carry it. With it true the same send reaches the worker.
#[test]
fn with_send_mid_run_off_a_decision_is_answered_ended_and_is_in_the_next_brief() {
    use crate::ports::job_runner::live::LiveJobRunner;
    use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, Workers, no_lane_token};
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, PostKind};
    use crate::worker::protocol::Message;
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::io::{BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Decision,
            ticket: Some(id),
            reply_to: None,
            body: "Use the new crate.".to_string(),
        })
        .unwrap();
    let line = amendments(&store, id).unwrap();

    // A worker that answers every send `sent` and keeps its text.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            receiving.receive(message);
        }
    });
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept = seen.clone();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(Message::Send { id, text, .. })) = crate::worker::read(&mut reader) {
            kept.lock().unwrap().push(text);
            let ok = serde_json::json!("sent");
            replies
                .write_all(Message::Reply { id, ok }.line().as_bytes())
                .unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let dir = temp_dir("send-mid-run");
    let runner = |send_mid_run| RemoteJobRunner {
        workers: workers.clone(),
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run,
    };
    let job = JobHandle(format!("t-{}-build-1000-1", id.0));

    assert_eq!(
        runner(false).send(&job, &line).unwrap(),
        harness::Sent::Ended
    );
    assert!(seen.lock().unwrap().is_empty());
    assert!(
        amendments(&store, id)
            .unwrap()
            .contains("Use the new crate.")
    );

    assert_eq!(runner(true).send(&job, &line).unwrap(), harness::Sent::Sent);
    assert_eq!(*seen.lock().unwrap(), [line]);
}

/// A repair a ruling started is told the ruling's words only while they
/// hold: an owner record ended before the repair starts is left out of
/// the brief.
#[test]
fn a_repair_brief_leaves_out_a_ruling_that_stopped_holding() {
    use crate::store::OwnerSaid;
    use crate::store::Terms;
    use crate::store::testing::{store, ticket};
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let park = serde_json::json!({
        "step": "check", "reason": "job_failed", "seen": "the check failed", "logs": [],
    });
    store.append_event(id, "parked", &park).unwrap();
    let decision = store
        .record_owner_said_with(
            &OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Retry the check on the other host.",
                recorded_by: "surveyor",
                said_at: store.now(),
            },
            &Terms {
                asked: Some("What now?"),
                covers: Some("one retry"),
                life: crate::store::Life::Standing,
                ..Terms::default()
            },
        )
        .unwrap();
    let ruling = decision.name();
    store
        .append_event(id, "unparked", &serde_json::json!({"ruling": ruling}))
        .unwrap();
    let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
    assert!(
        brief.contains("Retry the check on the other host."),
        "{brief}"
    );
    assert!(brief.contains("act on the ruling"), "{brief}");

    store
        .end_decision(&ruling, "flywheel", "the owner changed course")
        .unwrap();
    let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
    assert!(brief.contains("the check failed"), "{brief}");
    assert!(
        !brief.contains("Retry the check on the other host."),
        "{brief}"
    );
    assert!(!brief.contains("act on the ruling"), "{brief}");
    assert!(brief.contains("no longer holds"), "{brief}");

    let (store, clock) = crate::store::testing::store();
    let id = ticket(&store, "two", &[]).id;
    store.append_event(id, "parked", &park).unwrap();
    let note = store
        .record_decision(
            id,
            crate::store::DecisionKind::Owner,
            "Approve the action.",
            None,
            None,
            None,
        )
        .unwrap();
    let ruling = note.name();
    store
        .append_event(id, "unparked", &serde_json::json!({"ruling": ruling}))
        .unwrap();
    let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
    assert!(brief.contains("Approve the action."), "{brief}");
    clock.advance(std::time::Duration::from_secs(1));
    store
        .record_owner_said_with(
            &OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Do not approve.",
                recorded_by: "surveyor",
                said_at: store.now(),
            },
            &Terms {
                keep_list: Some(crate::store::KeepItem::Credentials),
                ..Terms::default()
            },
        )
        .unwrap();
    let brief = answered_park(&store, id, &ruling, "BRIEF".to_string()).unwrap();
    assert!(!brief.contains("Approve the action."), "{brief}");
    assert!(!brief.contains("Do not approve."), "{brief}");
    assert!(!brief.contains("act on the ruling"), "{brief}");
    assert!(brief.contains("no longer holds"), "{brief}");
}

/// A runner for a fake remote host "lane-host" whose worker answers `result`
/// with `ended` and a `cancel` with an error saying `cancel_error`.
fn t849_runner(
    dir: &std::path::Path,
    ended: crate::worker::protocol::Ended,
    cancel_error: &str,
) -> crate::ports::job_runner::remote::RemoteJobRunner {
    use crate::ports::job_runner::live::LiveJobRunner;
    use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, Workers, no_lane_token};
    use crate::worker::protocol::{CallError, Message};
    use crate::worker::tests::{RIGHT, worker_config};
    use std::io::{BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            receiving.receive(message);
        }
    });
    let mut replies = server.try_clone().unwrap();
    let cancel_error = cancel_error.to_string();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            let line = match message {
                Message::Result { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::to_value(&ended).unwrap(),
                },
                Message::Cancel { id, .. } if cancel_error.is_empty() => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                // The job is not there (t-888: a stop that failed asks first).
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Cancel { id, .. } => Message::Error {
                    id,
                    error: CallError {
                        kind: "failed".to_string(),
                        message: cancel_error.clone(),
                        wait_secs: None,
                    },
                },
                _ => continue,
            };
            replies.write_all(line.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    }
}

fn t849_ended(files: Vec<crate::worker::protocol::JobFile>) -> crate::worker::protocol::Ended {
    use crate::ports::job_runner::{JobOutput, JobState, Usage};
    crate::worker::protocol::Ended {
        manifest: None,
        state: JobState::Failed,
        exit: "stopped".to_string(),
        log: "text".to_string(),
        tokens: None,
        usage: Usage::default(),
        cut: true,
        output: JobOutput::None,
        files,
    }
}

/// t-849: a stop of a job on a remote host that fails names the worker's own
/// error, not a path of yardd's own `jobs/` dir. A job it ended with no files
/// is collected, not an error (t-920).
#[test]
fn a_failed_stop_of_a_remote_job_names_the_host_not_a_local_jobs_path() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t849");
    // Not `stopped` or `lost`: those are let through with no files (t-967).
    let mut ended = t849_ended(Vec::new());
    ended.exit = "1".to_string();
    let runner = t849_runner(&dir, ended, "worker lane-host: no such job");
    let key = "t-1-build-1000-1";
    let stop = runner.stop(key).unwrap_err().to_string();
    assert!(stop.contains("lane-host"), "{stop}");
    assert!(!stop.contains("jobs/"), "{stop}");
    // No files and no local dir: collected, as the worker ended it.
    assert!(runner.result(&JobHandle(key.to_string())).is_ok());
}

/// t-849: a job with no files whose local dir exists (a partial copy before)
/// still gets its exit mark and returns, as before.
#[test]
fn a_remote_job_ended_with_no_files_marks_its_existing_local_dir() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t849-empty");
    let runner = t849_runner(&dir, t849_ended(Vec::new()), "x");
    let key = "t-1-build-1000-1";
    std::fs::create_dir_all(runner.policy.state().join(key)).unwrap();
    runner.result(&JobHandle(key.to_string())).unwrap();
    let exit = std::fs::read_to_string(runner.policy.state().join(key).join("exit")).unwrap();
    assert_eq!(exit, "stopped");
}

/// D-883-1: a job its worker ended `lost` with no files, and no local dir,
/// is read, not failed: its dir is made, its `exit` says `lost`, and the
/// runner reports it recorded lost, so the pass ends uncounted.
#[test]
fn a_remote_job_ended_lost_with_no_files_and_no_local_dir_is_read_as_lost() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t883-lost");
    let mut ended = t849_ended(Vec::new());
    ended.exit = "lost".to_string();
    let runner = t849_runner(&dir, ended, "x");
    let key = "t-1-build-1000-1";
    let job = JobHandle(key.to_string());
    assert!(!runner.recorded_lost(&job));
    let result = runner.result(&job).unwrap();
    assert!(result.cut);
    assert!(runner.recorded_lost(&job));
    let exit = std::fs::read_to_string(runner.policy.state().join(key).join("exit")).unwrap();
    assert_eq!(exit, "lost");
}

/// t-920: a job its worker ended `stopped` with no files, and no local dir,
/// is collected like a `lost` one, not an error on every pass.
#[test]
fn a_remote_job_ended_stopped_with_no_files_and_no_local_dir_is_collected() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t920-stopped");
    let runner = t849_runner(&dir, t849_ended(Vec::new()), "x");
    let key = "t-1-build-1000-1";
    let result = runner.result(&JobHandle(key.to_string()));
    assert!(result.is_ok(), "{:?}", result.err().map(|e| e.to_string()));
    let exit = std::fs::read_to_string(runner.policy.state().join(key).join("exit")).unwrap();
    assert_eq!(exit, "stopped");
}

/// t-920: a job its worker ended with an exit other than `stopped` or `lost`
/// (a code, a signal) and no files, and no local dir, is collected too, and
/// its copy of `exit` is the worker's. Before t-920 each was an error.
#[test]
fn a_remote_job_ended_with_any_other_exit_and_no_files_is_collected_with_that_exit() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t920-other-exits");
    for (n, exit) in ["1", "137", "failed", "timeout"].into_iter().enumerate() {
        let mut ended = t849_ended(Vec::new());
        ended.exit = exit.to_string();
        let sub = dir.join(n.to_string());
        std::fs::create_dir_all(&sub).unwrap();
        let runner = t849_runner(&sub, ended, "x");
        let key = "t-1-build-1000-1";
        let result = runner.result(&JobHandle(key.to_string()));
        assert!(result.is_ok(), "{exit}: {:?}", result.err());
        let mark = runner.policy.state().join(key).join("exit");
        assert_eq!(std::fs::read_to_string(mark).unwrap(), exit);
    }
}

/// t-920: a check, a fix and a questions job its worker ended `stopped` with
/// no files are each collected, and read again the same way: no pass after
/// the first errors on them.
#[test]
fn stopped_remote_jobs_of_each_kind_with_no_files_are_collected_on_every_pass() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t920-kinds");
    let runner = t849_runner(&dir, t849_ended(Vec::new()), "x");
    for key in ["t-1-check-1000-1", "t-1-fix-1000-2", "t-1-questions-1000-3"] {
        for pass in 0..2 {
            let result = runner.result(&JobHandle(key.to_string()));
            assert!(result.is_ok(), "{key}, pass {pass}: {:?}", result.err());
            let exit = runner.policy.state().join(key).join("exit");
            assert_eq!(std::fs::read_to_string(exit).unwrap(), "stopped", "{key}");
        }
    }
}

/// A restart must end a job whose persisted handle no longer exists in the runner.
#[test]
fn restart_ends_a_job_whose_stored_handle_is_missing_from_the_runner() {
    use crate::ports::job_runner::JobKind;
    use crate::ports::job_runner::live::LiveJobRunner;
    use crate::service::Shared;
    use crate::store::Store;
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::sync::Arc;

    let dir = temp_dir("t1336-missing-job");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let runner = LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live());
    let shared = Shared::new(1);
    let slots = shared.slots("lane-host");
    let repo = store.ticket(ticket).unwrap().repo;
    slots.reserve_numbered(
        &job.key,
        None,
        crate::service::gate::Need::of(&config, &repo, ticket),
        None,
    );
    assert_eq!(slots.in_use(), 1);

    crate::service::reserve_unfinished(
        &store,
        &config,
        "lane-host",
        &shared,
        &runner,
        None,
        Some(&[]),
    )
    .unwrap();
    assert!(
        store.unfinished_jobs_on("lane-host").unwrap().is_empty(),
        "the missing job must end on restart"
    );
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert!(shared.lock().unstopped.is_empty());
    let ended = store.jobs(ticket).unwrap();
    assert_eq!(ended[0].log.as_deref(), Some(crate::store::LOST_UNREAD));
    assert!(ended[0].ended_at.is_some());
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(crate::ports::clock::SystemClock);
    let (_, status) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(!status.contains("stopping:"), "{status}");
    let lease = std::time::Duration::from_secs(60);
    store.claim(ticket, "lane-host", lease).unwrap();
    let held = crate::store::Held {
        ticket,
        holder: "lane-host",
        lease,
    };
    let (next, left_behind) = store.reserve_job(held, run, JobKind::Check, true).unwrap();
    assert!(!left_behind);
    assert_ne!(next.key, job.key);
}

/// A stop without a prior job.stopped event ends a missing job on the first try.
#[test]
fn stop_jobs_ends_a_missing_job_without_a_stopped_event() {
    use crate::ports::job_runner::{JobKind, live::LiveJobRunner};
    use crate::service::{Shared, pass::stop_jobs};
    use crate::store::Store;
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::sync::Arc;

    let dir = temp_dir("t1336-stop-missing");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let runner = LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live());
    let shared = Shared::new(1);
    let slots = shared.slots("lane-host");
    let repo = store.ticket(ticket).unwrap().repo;
    slots.reserve_numbered(
        &job.key,
        None,
        crate::service::gate::Need::of(&config, &repo, ticket),
        None,
    );
    assert!(
        store
            .events(ticket)
            .unwrap()
            .iter()
            .all(|event| event.name != "job.stopped")
    );
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    assert!(store.unfinished_jobs_on("lane-host").unwrap().is_empty());
    assert_eq!(slots.in_use(), 0);
    assert!(shared.lock().unstopped.is_empty());
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    assert_eq!(store.jobs(ticket).unwrap().len(), 1);
}

/// A job that still exists retains a result-read error rather than losing usage.
#[test]
fn stop_jobs_keeps_an_unreadable_result_when_the_job_still_exists() {
    use crate::ports::job_runner::{JobHandle, JobKind, JobRunner, live::LiveJobRunner};
    use crate::service::{Shared, pass::stop_jobs};
    use crate::store::Store;
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::sync::Arc;

    let dir = temp_dir("t1336-unreadable");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let runner = LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live());
    runner.tombstone(&job.key, JobKind::Build).unwrap();
    std::fs::create_dir(runner.state().join(&job.key).join("timeout")).unwrap();
    let error = runner
        .result(&JobHandle(job.key.clone()))
        .unwrap_err()
        .to_string();
    assert!(runner.find(&job.key).unwrap().is_some());
    let shared = Shared::new(1);
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    assert_eq!(store.unfinished_jobs_on("lane-host").unwrap().len(), 1);
    let state = shared.lock();
    assert_eq!(state.unstopped.get(&job.key), Some(&ticket));
    assert_eq!(state.stuck_stops[&job.key].error, error);
}

/// A worker that cannot answer find must not be mistaken for a missing job.
#[test]
fn stop_jobs_retries_when_find_fails_after_result_fails() {
    use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, Workers, no_lane_token};
    use crate::ports::job_runner::{JobKind, live::LiveJobRunner};
    use crate::service::{Shared, pass::stop_jobs};
    use crate::store::Store;
    use crate::worker::protocol::{CallError, Message};
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::io::{BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let dir = temp_dir("t1336-find-failed");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            receiving.receive(message);
        }
    });
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            let line = match message {
                Message::Cancel { id, .. } => {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Message::Reply {
                        id,
                        ok: serde_json::Value::Null,
                    }
                }
                Message::Result { id, .. } => Message::Error {
                    id,
                    error: CallError {
                        kind: "failed".to_string(),
                        message: "result unavailable".to_string(),
                        wait_secs: None,
                    },
                },
                Message::Find { id, .. } => Message::Error {
                    id,
                    error: CallError {
                        kind: "failed".to_string(),
                        message: "find unavailable".to_string(),
                        wait_secs: None,
                    },
                },
                _ => continue,
            };
            replies.write_all(line.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let shared = Shared::new(1);
    for expected in 1..=2 {
        stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), expected);
        assert_eq!(store.unfinished_jobs_on("lane-host").unwrap().len(), 1);
        let state = shared.lock();
        assert_eq!(state.unstopped.get(&job.key), Some(&ticket));
        assert!(
            state.stuck_stops[&job.key]
                .error
                .contains("find unavailable")
        );
    }
}

/// t-920: the stop of a ticket's jobs ends, in the store, a job of each kind
/// its worker ended `stopped` with no files: it leaves the unfinished list
/// and is not left to fail on every pass.
#[test]
fn stop_jobs_ends_each_kind_of_job_its_worker_ended_stopped_with_no_files() {
    use crate::ports::job_runner::JobKind;
    use crate::service::Shared;
    use crate::service::pass::stop_jobs;
    use crate::store::Store;
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t920-stop-jobs");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(
        &config,
        std::sync::Arc::new(crate::ports::clock::SystemClock),
    )
    .unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let kinds = [JobKind::Check, JobKind::Fix, JobKind::Questions];
    let mut keys = Vec::new();
    for kind in kinds {
        let job = store.new_job(run, ticket, kind).unwrap();
        store.set_job_handle(job.id, &job.key).unwrap();
        keys.push(job.key);
    }
    let runner = t849_runner(&dir, t849_ended(Vec::new()), "");
    let shared = Shared::new(1);
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    assert!(
        shared.lock().unstopped.is_empty(),
        "{:?}",
        shared.lock().unstopped
    );
    assert!(store.unfinished_jobs_on("lane-host").unwrap().is_empty());
    // A second pass has nothing to fail on.
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    for key in &keys {
        let exit = runner.policy.state().join(key).join("exit");
        assert_eq!(std::fs::read_to_string(exit).unwrap(), "stopped", "{key}");
    }
}

/// t-849: an exit mark that cannot be written names the job and the host.
#[test]
fn a_remote_exit_mark_that_cannot_be_written_names_the_job_and_host() {
    use crate::ports::job_runner::{JobHandle, JobRunner};
    use crate::worker::protocol::JobFile;
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t849-exit");
    let file = JobFile {
        name: "stderr".to_string(),
        bytes: 0,
    };
    let runner = t849_runner(&dir, t849_ended(vec![file]), "x");
    let key = "t-1-build-1000-1";
    std::fs::create_dir_all(runner.policy.state().join(key).join("exit")).unwrap();
    let error = runner
        .result(&JobHandle(key.to_string()))
        .unwrap_err()
        .to_string();
    assert!(error.contains("lane-host"), "{error}");
    assert!(error.contains(key), "{error}");
}

/// t-849: `stop_jobs` on a remote host whose worker fails the stop keeps the
/// job unstopped, and the line it logs names the worker's own error and no
/// path of yardd's own `jobs/` dir.
#[test]
fn stop_jobs_of_a_failed_remote_stop_logs_the_workers_error_and_no_local_path() {
    use crate::ports::job_runner::JobKind;
    use crate::service::Shared;
    use crate::service::pass::{stop_failure_line, stop_jobs};
    use crate::store::Store;
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t849-stop-jobs");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(
        &config,
        std::sync::Arc::new(crate::ports::clock::SystemClock),
    )
    .unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let runner = t849_runner(
        &dir,
        t849_ended(Vec::new()),
        "worker lane-host: no such job",
    );
    let shared = Shared::new(1);
    stop_jobs(&store, "lane-host", &shared, &runner, ticket, None).unwrap();
    assert_eq!(shared.lock().unstopped.get(&job.key), Some(&ticket));
    let error = runner.stop(&job.key).unwrap_err();
    let line = stop_failure_line(ticket, &job.key, &error);
    assert!(line.contains("lane-host: no such job"), "{line}");
    assert!(!line.contains("jobs/"), "{line}");
}

/// t-888: a job `job.stopped` recorded whose stop the host cannot do (its
/// dir is gone) is dropped from `unstopped` by the next stop, not retried.
#[test]
fn t888_stop_of_a_job_the_store_records_stopped_is_dropped() {
    use crate::ports::job_runner::JobKind;
    use crate::service::Shared;
    use crate::service::pass::stop_jobs;
    use crate::store::Store;
    use crate::worker::tests::temp_dir;
    let dir = temp_dir("t888-stop-jobs");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store = Store::open_configured(
        &config,
        std::sync::Arc::new(crate::ports::clock::SystemClock),
    )
    .unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let began = store.now();
    store
        .append_unless_ended_before(ticket, job.id, began, || {
            Ok(crate::conductor::Event::JobStopped {
                job: job.id,
                by: "coordinator".into(),
                why: Some("lost".into()),
                head: None,
                uncommitted: Vec::new(),
            }
            .to_row()?)
        })
        .unwrap();
    let runner = t849_runner(&dir, t849_ended(Vec::new()), "exit: No such file");
    let shared = Shared::new(1);
    shared.lock().unstopped.insert(job.key.clone(), ticket);
    stop_jobs(
        &store,
        "lane-host",
        &shared,
        &runner,
        ticket,
        Some(std::slice::from_ref(&job.key)),
    )
    .unwrap();
    assert_eq!(shared.lock().unstopped.get(&job.key), None);
}

/// t-967: a job its worker ended `stopped` with no files, and no local dir,
/// that a restart left unfinished must end as stopped and free its slot and
/// seat: `reserve_unfinished` stops it, and the copy of its result must not
/// refuse it (t-849's "no files to copy"), or the job is re-reserved and
/// retried on every registration.
#[test]
fn t967_reserve_unfinished_ends_a_remote_job_stopped_with_no_files() {
    use crate::ports::job_runner::JobKind;
    use crate::ports::job_runner::live::LiveJobRunner;
    use crate::ports::job_runner::remote::{Connection, RemoteJobRunner, Workers, no_lane_token};
    use crate::service::Shared;
    use crate::store::Store;
    use crate::worker::protocol::Message;
    use crate::worker::tests::{RIGHT, temp_dir, worker_config};
    use std::io::{BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    let dir = temp_dir("t967");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(ticket, "lane-host").unwrap();
    // A build takes a job seat and a check takes a build slot; the restart
    // left both unfinished on a ticket that is stopped.
    let job = store.new_job(run, ticket, JobKind::Build).unwrap();
    let check = store.new_job(run, ticket, JobKind::Check).unwrap();
    store
        .append_event(
            ticket,
            "parked",
            &serde_json::json!({"reason": "questions"}),
        )
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            receiving.receive(message);
        }
    });
    let mut replies = server.try_clone().unwrap();
    let ended = t849_ended(Vec::new());
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = crate::worker::read(&mut reader) {
            let line = match message {
                Message::Result { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::to_value(&ended).unwrap(),
                },
                // The worker knows the job (it ended `stopped`) and stops it.
                Message::Find { id, key } => Message::Reply {
                    id,
                    ok: serde_json::Value::String(key),
                },
                Message::Cancel { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                _ => continue,
            };
            replies.write_all(line.line().as_bytes()).unwrap();
        }
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let runner = RemoteJobRunner {
        workers,
        host: "lane-host".to_string(),
        lane_token: no_lane_token(),
        policy: LiveJobRunner::new(worker_config(&dir, "127.0.0.1:1", RIGHT).live()),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let shared = Shared::new(1);
    // What the jobs held before the registration.
    let slots = shared.slots("lane-host");
    let repo = store.ticket(ticket).unwrap().repo;
    slots.reserve_numbered(
        &check.key,
        None,
        crate::service::gate::Need::of(&config, &repo, ticket),
        None,
    );
    slots.reserve_job(
        &job.key,
        None,
        crate::service::gate::JobAsk {
            ticket: Some(ticket),
            repo,
            fix: false,
        },
    );
    assert_eq!((slots.in_use(), slots.jobs_in_use()), (1, 1));
    crate::service::reserve_unfinished(
        &store,
        &config,
        "lane-host",
        &shared,
        &runner,
        Some(&[]),
        Some(&[]),
    )
    .unwrap();
    // Both ended as the stopped ticket's, nothing holds the host's slot or
    // seat, and neither is retried.
    assert!(
        store.unfinished_jobs_on("lane-host").unwrap().is_empty(),
        "a job is still unfinished"
    );
    for ended in store.jobs(ticket).unwrap() {
        let log = ended.log.unwrap_or_default();
        assert!(
            log.starts_with("stopped: yardd stopped the ticket"),
            "{}: {log}",
            ended.key
        );
    }
    assert_eq!((slots.in_use(), slots.jobs_in_use()), (0, 0));
    for key in [&job.key, &check.key] {
        assert_eq!(slots.number(key), None);
        assert!(!shared.lock().unstopped.contains_key(key));
    }
}

/// A CI fix's section of a verify brief, from job 7 with its handoff.
fn ci_note() -> String {
    let handoff = Handoff {
        id: 1,
        job: JobId(7),
        ticket: TicketId(1),
        node: "fix_ci".to_string(),
        outcome: "done".to_string(),
        form: serde_json::json!({
            "changed": "raised the timeout",
            "check": "the test passed",
            "left_out": "",
            "weakened": "none",
            "approach": "never sent to a reviewer",
        }),
        at: Timestamp(0),
    };
    let checks = ["test".to_string()];
    ci_verify_note("c1..f1", &[(JobId(7), &checks[..], Some(handoff))])
}

/// t-1774: the lines of the brief every verify gets allow a P1 on a line a
/// CI fix deleted, as the CI fix's own section does.
#[test]
fn the_verify_brief_takes_a_p1_on_a_line_a_ci_fix_deleted() {
    let brief = include_str!("../../../briefs/verify.md");
    for part in [
        "on a line the fix diff added or changed, or on a line a CI fix or check repair in it deleted.",
        "a new P1 on a line it deleted",
    ] {
        assert!(brief.contains(part), "briefs/verify.md lacks: {part}");
    }
}

/// The rule a verify of a CI fix is given (t-1774, D-1774-1).
const CI_RULE: [&str; 8] = [
    "`git diff c1..f1`",
    "added, changed or deleted, and on no other line",
    "a new P1",
    "weakening, skipping or deleting a test or check",
    "hiding the failure",
    "unless the ticket or a recorded decision asks for it",
    "- `test`",
    "raised the timeout",
];

/// t-1774: a verify that reads a CI fix alone is told what it may raise,
/// the failed checks and the job's claims, and is not told to judge the
/// ticket.
#[test]
fn a_verify_of_a_ci_fix_alone_is_told_its_two_items_and_the_failed_checks() {
    let note = no_findings_note(false, None, Some(&ci_note()), true);
    let parts = [
        "## No finding was sent",
        "give `findings` as `{}`",
        "end with `approved`: `{\"findings\": {}}`",
    ];
    for part in parts.iter().chain(&CI_RULE) {
        assert!(note.contains(part), "{part}: {note}");
    }
    for absent in ["Judge the fix against", "never sent to a reviewer"] {
        assert!(!note.contains(absent), "{absent}: {note}");
    }
}

/// t-1774: a placed fix waiting with a CI fix is still judged against its
/// placing decision, and the two items apply to the CI fix's lines.
#[test]
fn a_placed_fix_with_a_ci_fix_is_judged_against_both() {
    let note = no_findings_note(
        false,
        Some(("D-1193-2", "fix the flake")),
        Some(&ci_note()),
        false,
    );
    let parts = [
        "decision D-1193-2, with no finding open: fix the flake",
        "Judge the fix against that decision.",
        "## The CI fix",
    ];
    for part in parts.iter().chain(&CI_RULE) {
        assert!(note.contains(part), "{part}: {note}");
    }
    let sent = no_findings_note(true, None, Some(&ci_note()), false);
    assert!(sent.starts_with("\n\n## The CI fix"), "{sent}");
}

/// t-1024: a finding that cites only `<path>:<line>` and quotes no code
/// leaves `holds_on_main` nothing but the file's presence on main to check,
/// so a line the branch added to a file main has passes as on main.
#[test]
fn a_line_only_citation_leaves_a_branch_added_line_unchecked() {
    let (paths, quotes) = citation("src/a.rs:42: the new loop never ends");
    assert_eq!(paths, vec!["src/a.rs".to_string()]);
    assert!(
        !quotes.is_empty(),
        "nothing is checked on main beyond the file's presence"
    );
}

/// t-1237: a verify of a fix placed with no open finding is told the
/// placing decision, that it names no id, and how to end either way; it
/// sees the fix's free evidence. A verify sent findings is told none of it.
#[test]
fn a_verify_sent_no_finding_is_told_the_placement_and_the_free_evidence() {
    let note = no_findings_note(
        false,
        Some(("D-1193-2", "fix the flake, give 20-run counts")),
        None,
        false,
    );
    for part in [
        "## No finding was sent",
        "decision D-1193-2, with no finding open: fix the flake, give 20-run counts",
        "give `findings` as `{}`",
        "end with `approved`: `{\"findings\": {}}`",
        "`{\"findings\": {}, \"new\": [\"...\"]}`",
    ] {
        assert!(note.contains(part), "{part}: {note}");
    }
    assert_eq!(
        no_findings_note(true, Some(("D-1-1", "x")), None, false),
        ""
    );
    let free = (JobId(25415), "20 runs: 20 passed".to_string());
    assert_eq!(
        free_evidence_note(Some(&free)),
        "\n\nEvidence from fix job 25415, keyed by no finding, a claim to check:\n\n\
         > 20 runs: 20 passed"
    );
    assert_eq!(free_evidence_note(None), "");
}

/// t-1237: a fix form's free evidence is read as one text, and an object
/// keyed by finding is none.
#[test]
fn a_fix_form_gives_free_evidence_as_one_text() {
    let free = serde_json::json!({"evidence": "20 runs: 20 passed\n"});
    assert_eq!(
        form_free_evidence(&free).as_deref(),
        Some("20 runs: 20 passed")
    );
    assert!(form_evidence(&free).is_empty());
    let keyed = serde_json::json!({"evidence": {"F-5": "ran it"}});
    assert_eq!(form_free_evidence(&keyed), None);
}

/// `flake = fail` counts a flaky test as failed beside the first run's log,
/// which says it failed, and not beside the rerun's, on this host or copied
/// from a worker, which says it passed (t-1386).
#[test]
fn a_flaky_test_is_not_failed_beside_the_reruns_log() {
    for (log, expected) in [
        ("jobs/t-1-check-1-1/stdout", vec!["b", "a"]),
        ("jobs/t-1-check-1-1-rerun/stdout", vec!["b"]),
        ("jobs/t-1-check-1-1/rerun/stdout", vec!["b"]),
    ] {
        let mut result = JobResult {
            log: log.to_string(),
            tokens: None,
            usage: Default::default(),
            output: JobOutput::Check {
                failed: vec!["b".to_string()],
                failed_on_base: Vec::new(),
                exit: "exit 101".to_string(),
                flaky: vec!["a".to_string()],
                running: Vec::new(),
                base_timed_out: false,
                token_lost: false,
                test_report: None,
            },
            errors: None,
            cut: false,
        };
        super::checks::fail_flaky(&mut result);
        let JobOutput::Check { failed, .. } = result.output else {
            panic!("expected a check");
        };
        assert_eq!(failed, expected, "{log}");
    }
}

/// What `read` answers from a conductor on fakes over `store`.
fn on_conductor<T>(store: &Store, ticket: &Ticket, read: impl FnOnce(&Conductor) -> T) -> T {
    use crate::ports::git::fake::FakeGit;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::ports::job_runner::fake::FakeJobRunner;
    let (jobs, git, code_host) = (FakeJobRunner::new(), FakeGit::new(), FakeCodeHost::new());
    let lease = Duration::from_secs(600);
    let config = crate::conductor::settings::testing::config_leased(&ticket.repo, lease);
    read(&Conductor {
        store,
        code_host: &code_host,
        jobs: &jobs,
        git: &git,
        holder: "lane".into(),
        host: "lane".into(),
        passes: crate::testing::temp_path("kept-state-pass"),
        repo: ticket.repo.clone(),
        config: Arc::new(config),
        fresh: None,
        hosts: None,
        others: None,
        retake: None,
        told_main_red: Default::default(),
    })
}

/// What a ticket's history holds ever more of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Longer {
    Edits,
    Reviews,
    ReviewsAskedAgain,
    /// Parks since the build's baseline, each released.
    Parks,
    /// Verdicts on other heads and earlier attempts on this one, fixes and
    /// verifies of other findings, CI fix rounds and stopped jobs.
    Evidence,
}

/// A longer history must not make each choice of work slower, or a busy
/// ticket stops the lane; and the choice stays the same. With review trust on
/// neither a review that counts nor one asked for again is read again.
#[test]
fn choosing_work_reads_no_more_of_a_longer_history() {
    use crate::store::testing::{count_operation, store, ticket};
    use crate::store::{REVIEW_ASKED_AGAIN, REVIEW_WORKER, ReceiptAnswer, ReviewAnswer};

    let read = |trusted: bool, longer: Longer, size: usize| {
        let case = format!("trusted {trusted}, {size} {longer:?}");
        let (mut store, _) = store();
        let ticket = ticket(&store, "long history", &[]);
        if trusted {
            store.trust_reviews("admin").unwrap();
        }
        let run = store.start_run(ticket.id, "lane").unwrap();
        let add = |name: &str, payload| store.append_event(ticket.id, name, &payload).unwrap();
        let ordered = |kind: JobKind, head: &str| {
            let job = store.new_job(run, ticket.id, kind).unwrap();
            if trusted {
                let nonce = store
                    .order_review(&job.key, &CommitSha(head.into()))
                    .unwrap();
                let answer = ReviewAnswer {
                    key: job.key.clone(),
                    nonce,
                    head: head.into(),
                };
                store
                    .record_receipt(&answer, ReceiptAnswer::Started, "conn", 1)
                    .unwrap()
                    .unwrap();
            }
            job.id
        };
        let by = trusted.then_some(REVIEW_WORKER);
        let review = |head: &str| {
            let job = ordered(JobKind::Review, head);
            add(
                "review.done",
                json!({"job": job.0, "review": 1, "commit": head, "findings": [],
                       "kind": "code", "by": by}),
            );
            job
        };
        let verified = |head: &str, open: usize| {
            let job = ordered(JobKind::Verify, head);
            add(
                "verify.done",
                json!({"job": job.0, "commit": head, "open": [open], "by": by}),
            );
            job
        };
        let holds = json!({"workflow": "ci", "job": "test", "binary": "bin", "test": "holds"});
        for n in 0..size {
            match longer {
                Longer::Edits => {
                    add("ticket.edited", json!({"by": format!("role {n}")}));
                }
                Longer::Reviews => {
                    review(&format!("old{n}"));
                }
                Longer::ReviewsAskedAgain => {
                    let head = format!("old{n}");
                    review(&head);
                    add(REVIEW_ASKED_AGAIN, json!({"commit": head, "epoch": 1}));
                }
                Longer::Parks => {}
                Longer::Evidence => {
                    let (head, finding) = (format!("old{n}"), 100 + n);
                    add("verdict.posted", json!({"head": head, "state": "failure"}));
                    add(
                        "fix.done",
                        json!({"job": 1, "commit": head, "round": 1, "findings": [finding]}),
                    );
                    verified(&head, finding);
                    add(
                        "verdict.posted",
                        json!({"head": "c1", "state": "failure", "failed_in": [[5, n + 1, [holds]]]}),
                    );
                    let fixed = store.new_job(run, ticket.id, JobKind::Fix).unwrap().id;
                    add(
                        "fix.done",
                        json!({"job": fixed.0, "commit": head, "round": 1, "node": "fix_ci"}),
                    );
                    add(
                        "fix_ci.flake",
                        json!({"job": fixed.0, "commit": head, "what": "slow"}),
                    );
                    add("fix_ci.blocked", json!({"job": fixed.0, "kind": "other"}));
                    add("job.stopped", json!({"job": fixed.0, "by": "chief"}));
                }
            }
        }
        // Finding 7 was sent to a fix and kept open with a quote; finding 8
        // was only added by that verify.
        add(
            "fix.done",
            json!({"job": 1, "commit": "f1", "round": 1, "findings": [7]}),
        );
        let kept = verified("f1", 7);
        verified("f1", 8);
        let quote = json!({"quotes": {"7": {"file": "a.rs", "line": "x", "why": "still"}}});
        store
            .insert_handoff(kept, ticket.id, "verify", "done", &quote)
            .unwrap();
        // One nobody trusted wrote does not count.
        if trusted {
            add(
                "verify.done",
                json!({"job": 1, "commit": "f1", "open": [9], "by": "admin"}),
            );
        }
        let ci_fix = store.new_job(run, ticket.id, JobKind::Fix).unwrap().id;
        store
            .insert_handoff(
                ci_fix,
                ticket.id,
                "fix_ci",
                "done",
                &json!({"traps": "a slow disk"}),
            )
            .unwrap();
        add(
            "fix.done",
            json!({"job": ci_fix.0, "commit": "f2", "round": 1, "node": "fix_ci"}),
        );
        add(
            "job.stopped",
            json!({"job": ci_fix.0, "by": "chief", "why": "wrong ticket"}),
        );
        add(
            "verdict.posted",
            json!({"head": "c1", "state": "failure", "failed_in": [[5, 1, [holds]]]}),
        );
        add("verdict.posted", json!({"head": "c1", "state": "success"}));
        add("build.baseline", json!({"head": "b1"}));
        if longer == Longer::Parks {
            for _ in 0..size {
                add(
                    "parked",
                    json!({"reason": "environment", "step": "build", "seen": "", "logs": []}),
                );
                add("unparked", json!({"by": "yard"}));
            }
        }
        add("questions.done", json!({"job": 9, "questions": []}));
        let job = review("c1");
        for started in [JobId(9), job] {
            add("job.started", json!({"job": started.0, "revision": 1}));
        }
        add(
            "job.retried",
            json!({"job": job.0, "kind": "review", "rule": "no_verdict"}),
        );
        let operation = count_operation(&mut store);
        on_conductor(&store, &ticket, |conductor| {
            let facts = conductor.recorded_facts(ticket.id).unwrap();
            assert!(facts.questions_asked, "{case}");
            let counted = match longer {
                Longer::Reviews => size + 1,
                _ => 1,
            };
            assert_eq!(facts.reviewed.len(), counted, "{case}");
            assert!(
                conductor
                    .retry_chain(ticket.id, run, JobKind::Review, None)
                    .is_ok()
            );
            assert_eq!(conductor.stopped_job(ticket.id, job).unwrap(), None);
            let stopped = conductor.stopped_job(ticket.id, ci_fix).unwrap();
            assert_eq!(stopped.as_deref(), Some("chief: wrong ticket"), "{case}");
            let rounds = conductor.earlier_fix_ci_rounds(ticket.id).unwrap();
            assert!(rounds.contains("a slow disk"), "{case}: {rounds}");
            // The test failed on `c1` in attempt 1 of run 5, not of run 6.
            let failed_before = |run: i64| {
                let posted: super::ci_verdict::Posted = serde_json::from_value(
                    json!({"head": "c1", "failed_in": [[run, 50, [holds]]]}),
                )
                .unwrap();
                let test = &posted.failed_in[0].2[0];
                conductor
                    .failed_before(ticket.id, &posted, None, test)
                    .unwrap()
            };
            assert!(failed_before(5), "{case}");
            assert!(!failed_before(6), "{case}");
            let findings = [FindingId(7), FindingId(8), FindingId(9)];
            let survived = conductor.survived_fix(ticket.id, &findings).unwrap();
            assert_eq!(survived, [FindingId(7)], "{case}");
            let quotes = conductor.verify_quotes(ticket.id, &findings).unwrap();
            let quoted: Vec<_> = quotes.iter().map(|(id, job, _)| (*id, *job)).collect();
            assert_eq!(quoted, [(FindingId(7), kept)], "{case}");
            let verdict = |head: &str| {
                let head = CommitSha(head.into());
                conductor.last_verdict(ticket.id, &head).unwrap()
            };
            assert_eq!(verdict("c1").unwrap().state, "success", "{case}");
            assert!(verdict("none").is_none(), "{case}");
            assert_eq!(conductor.forgiven_note(ticket.id).unwrap(), None);
        });
        let baseline = build_baseline(&store, ticket.id).unwrap();
        assert_eq!(baseline, Some(CommitSha("b1".into())), "{case}");
        // What the write that starts a job reads of its earlier starts.
        assert_eq!(store.job_starts(ticket.id, job).unwrap().len(), 1, "{case}");
        operation.taken().event_rows
    };
    for (trusted, longer) in [
        (false, Longer::Edits),
        (true, Longer::Edits),
        (true, Longer::Reviews),
        (true, Longer::ReviewsAskedAgain),
        (false, Longer::Parks),
        (false, Longer::Evidence),
        (true, Longer::Evidence),
    ] {
        assert_eq!(
            read(trusted, longer, 3),
            read(trusted, longer, 30),
            "trusted {trusted}, {longer:?}"
        );
    }
}

/// With review trust on, a review the review worker did not write never
/// stands in the state work is chosen by: the head would merge unreviewed.
#[test]
fn an_uncounted_review_is_not_in_the_state_work_is_chosen_by() {
    use crate::store::testing::{store, ticket};

    let (store, _) = store();
    let ticket = ticket(&store, "uncounted review", &[]);
    store.trust_reviews("admin").unwrap();
    for (name, payload) in [
        ("questions.done", json!({"job": 9, "questions": []})),
        (
            "review.done",
            json!({"job": 1, "review": 1, "commit": "c1", "findings": [], "kind": "code",
                   "by": "admin"}),
        ),
    ] {
        store.append_event(ticket.id, name, &payload).unwrap();
    }
    assert_eq!(store.facts(ticket.id).unwrap().reviewed.len(), 1);
    on_conductor(&store, &ticket, |conductor| {
        let facts = conductor.recorded_facts(ticket.id).unwrap();
        assert!(facts.questions_asked);
        assert_eq!(facts.reviewed.len(), 0);
    });
}

/// A build's saved starting head ends with the build it was saved for: a
/// later one starting from it would lose or repeat work.
#[test]
fn a_build_baseline_ends_with_its_build() {
    use crate::store::testing::{store, ticket};

    for (after, stands) in [
        (vec![], true),
        (vec![("parked", json!({"reason": "environment"}))], true),
        (
            vec![
                ("parked", json!({"reason": "nothing_built"})),
                ("parked", json!({"reason": "environment"})),
            ],
            false,
        ),
        (vec![("ticket.edited", json!({"by": "owner"}))], false),
        (
            vec![("build.done", json!({"job": 1, "commit": "c1"}))],
            false,
        ),
    ] {
        let (store, _) = store();
        let ticket = ticket(&store, "baseline", &[]);
        let add = |name: &str, payload: &serde_json::Value| {
            store.append_event(ticket.id, name, payload).unwrap()
        };
        add("build.baseline", &json!({"head": "b1"}));
        for (name, payload) in &after {
            add(name, payload);
        }
        assert_eq!(
            build_baseline(&store, ticket.id).unwrap(),
            stands.then(|| CommitSha("b1".into())),
            "{after:?}"
        );
    }
}
