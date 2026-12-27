use super::*;

/// Finding A is held for surveyor and B is not. A verify sent both is left
/// running (its pass died); surveyor settles A meanwhile; the verify then
/// answers `open: [A], surveyor: [A]`. Settlement is final: A stays closed,
/// B closes, and the ticket merges instead of parking for ever.
#[test]
fn a_verify_already_running_cannot_undo_a_settlement() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            (
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            ),
            (
                "src/widget.rs:9: off by one".to_string(),
                Cause::Implementation,
            ),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let a = FindingId(1);
    // The fix is pushed; CI has not been read on it yet.
    let outcome = world.run(ticket).outcome;
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");

    // A verify started on both findings by a pass that then died.
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Verify).unwrap();
    world.store.set_job_commit(job.id, &sha("c2")).unwrap();
    let stale = JobOutput::Verify {
        quotes: quoted(&[a]),
        reading: None,
        open: vec![a],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![a],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, stale);
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Verify,
        worktree: world.worktree(ticket).path,
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: world.store.open_findings(ticket).unwrap(),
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
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    assert_eq!(spec.findings.len(), 2);
    let handle = world.jobs.start(&job.key, &spec).unwrap();
    world.store.set_job_handle(job.id, &handle.0).unwrap();

    let settled = Event::FindingsSettled {
        findings: vec![a],
        by: "surveyor".to_string(),
        cause: Some(yard::store::Cause::Disputed),
        ruling: None,
    };
    let (name, payload) = settled.to_row().unwrap();
    world
        .store
        .settle_findings(ticket, &[a], &name, &payload)
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let verifies = world
        .job_kinds()
        .into_iter()
        .filter(|k| *k == JobKind::Verify);
    assert_eq!(verifies.count(), 1);
}

/// A fix job that refutes every finding changes no file. It completes with
/// the head unchanged, and the verify gets the fix report and an empty diff.
#[test]
fn a_fix_that_changes_nothing_keeps_the_head_and_the_verify_gets_its_report() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The fix leaves the worktree as it was.
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let fixed: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "fix.done")
        .collect();
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0].payload["commit"], "c1");
    let report = fixed[0].payload["report"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&report).is_file(), "{report}");
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(
        verify.brief.contains("The fix changed no file"),
        "{}",
        verify.brief
    );
    assert!(verify.brief.contains("## Fix report"));
    assert_eq!(world.git.pushed(), [sha("c1")]);
    // No `EVIDENCE` block and no commit: no new park, and nothing recorded
    // as evidence (D-144-1).
    assert!(
        !world
            .record(ticket)
            .contains(&"finding.evidence".to_string())
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let bodies = world.code_host.bodies();
    assert!(bodies.iter().all(|(_, body)| !body.contains("## Evidence")));
}

/// D-474-1: a direct run at the verify of a fix that changed no file stops
/// before the step writes the evidence to the PR body.
#[test]
fn a_direct_run_at_verify_writes_no_pr_body_and_leaves_the_record_as_it_is() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let started = |kind| {
        if kind == JobKind::Fix {
            world.git.leave_unchanged();
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    world.jobs.unread(&[JobKind::Verify]);

    let stopped = conductor.run(ticket);

    assert!(
        matches!(
            stopped,
            Err(ConductorError::NeedsYardd {
                step: Step::Verify,
                ..
            })
        ),
        "{stopped:?}"
    );
    assert!(world.code_host.bodies().is_empty());
    let before = world.store.events(ticket).unwrap();
    world.git.locate_next(Located::Missing);
    world.code_host.fail_next_set_pr_body();
    assert!(matches!(
        conductor.run(ticket),
        Err(ConductorError::NeedsYardd { .. })
    ));
    assert_eq!(world.store.events(ticket).unwrap(), before);
    assert!(
        world
            .jobs
            .started()
            .iter()
            .all(|spec| spec.kind != JobKind::Verify)
    );
}

/// A pass that dies after the fix job's commit and before `fix.done` leaves
/// nothing to commit. The resumed pass takes the head from the worktree, so
/// the fix commit is pushed and the verify gets a diff, not an empty range.
#[test]
fn a_fix_committed_before_the_pass_died_is_pushed_and_verified() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "src/widget.rs:9: a fifth item is dropped".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The first fix job ends without `fix.done`: the pass stops there.
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let died = drive(&world, ticket);
    assert!(matches!(died, Outcome::Park(_)), "{died:?}");
    assert!(!world.record(ticket).contains(&"fix.done".to_string()));

    // The fix commit exists in the worktree; the resumed pass finds nothing
    // to commit.
    world
        .git
        .commit(&world.worktree(ticket), "the fix job's own commit")
        .unwrap();
    world.git.leave_unchanged();
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let events = world.store.events(ticket).unwrap();
    let fixed = events.iter().find(|e| e.name == "fix.done").unwrap();
    assert_eq!(fixed.payload["commit"], "c2");
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(verify.brief.contains("git diff c1..c2"), "{}", verify.brief);
    assert!(!verify.brief.contains("The fix changed no file"));
}

/// A pass that dies after the build job's commit and before `build.done`
/// leaves nothing to commit. The resumed pass takes the head from the
/// worktree rather than committing again, which live git refuses.
#[test]
fn a_build_committed_before_the_pass_died_is_pushed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The first build job ends without `build.done`: the pass stops there.
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let died = drive(&world, ticket);
    assert!(matches!(died, Outcome::Park(_)), "{died:?}");
    assert!(!world.record(ticket).contains(&"build.done".to_string()));

    // The build commit exists in the worktree; the resumed pass finds
    // nothing to commit.
    world
        .git
        .commit(&world.worktree(ticket), "the build job's own commit")
        .unwrap();
    world.git.leave_unchanged();
    assert_eq!(drive(&world, ticket), Outcome::Done);

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["commit"], "c1");
    assert_eq!(world.git.pushed(), [sha("c1")]);
}

/// A behaviour finding the verify judges older than this change closes, and
/// a ticket is filed for it in the same transaction as `verify.done`.
#[test]
fn a_preexisting_behaviour_finding_closes_with_a_ticket_of_its_own() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "the widget crashes on an empty list (src/widget.rs)".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    let older = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: vec![FindingId(1)],
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, older);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    let filed = names.iter().position(|n| n == "finding.filed").unwrap();
    assert_eq!(names[filed + 1], "verify.done");
    let tickets = world.store.list_tickets().unwrap();
    assert_eq!(tickets.len(), 2);
    assert!(
        tickets[1]
            .title
            .contains("the widget crashes on an empty list")
    );
}

/// A behaviour review that finds `texts`, then a verify that judges every
/// one pre-existing, sees `elsewhere` and gives `titles`.
pub(super) fn verify_files(
    world: &World,
    texts: &[&str],
    elsewhere: &[&str],
    titles: &[(&str, &str)],
) {
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: texts
            .iter()
            .map(|text| (text.to_string(), Cause::Implementation))
            .collect(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Behaviour, JobState::Succeeded, review);
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: (1..=texts.len() as i64).map(FindingId).collect(),
        causes: Vec::new(),
        elsewhere: elsewhere.iter().map(|text| text.to_string()).collect(),
        titles: titles
            .iter()
            .map(|(key, title)| (key.to_string(), title.to_string()))
            .collect(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
}

/// The titles of the tickets after the first, as filed.
fn filed_titles(world: &World) -> Vec<String> {
    let tickets = world.store.list_tickets().unwrap();
    tickets[1..]
        .iter()
        .map(|ticket| ticket.title.clone())
        .collect()
}

/// descriptions.md, section 7: yardd files a pre-existing finding and an
/// `elsewhere` string under the titles the verify gave, with the finding's
/// text first in the body; a title key naming neither is ignored and the
/// verify's event records it.
#[test]
fn a_verify_s_titles_name_the_tickets_it_files() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    verify_files(
        &world,
        &["src/widget.rs:4: the widget crashes on an empty list"],
        &["src/list.rs:9: the list loses its last item"],
        &[
            ("1", "An empty widget no longer crashes"),
            ("elsewhere:0", "A list keeps its last item"),
            ("99", "Nothing"),
            ("elsewhere:5", "Nothing either"),
        ],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        filed_titles(&world),
        [
            "An empty widget no longer crashes",
            "A list keeps its last item"
        ]
    );
    let tickets = world.store.list_tickets().unwrap();
    assert!(
        tickets[1]
            .body
            .starts_with("src/widget.rs:4: the widget crashes on an empty list"),
        "{}",
        tickets[1].body
    );
    assert!(
        tickets[2]
            .body
            .starts_with("src/list.rs:9: the list loses its last item"),
        "{}",
        tickets[2].body
    );
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    assert!(warning.contains("99, elsewhere:5"), "{warning}");
    let started = world.jobs.started();
    let verify = started.iter().find(|s| s.kind == JobKind::Verify).unwrap();
    assert!(
        verify
            .brief
            .contains("Each title in `titles` is at most 80 characters."),
        "{}",
        verify.brief
    );
}

/// D-506-1: a pre-existing finding or an `elsewhere` string is filed only
/// when the code it cites is on main as it says. A finding quoting a line
/// main no longer has, and a sighting in a file main lacks, close here with
/// no ticket, and `verify.done` says each was not found on main.
#[test]
fn a_finding_whose_cited_code_main_lacks_files_no_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_absent_on_main(&["let fields = text.split(',');"]);
    world.git.set_not_on_main(&["src/gone.rs", "worker.toml"]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: `let fields = text.split(',');` drops the last field",
            "src/widget.rs:9: `let n = list[0];` panics on an empty list",
            "`test_threads` in worker.toml is rejected",
            "the widget panics on an empty list",
        ],
        &[
            "src/gone.rs:3: the gone module leaks a handle",
            "src/list.rs:9: the list loses its last item",
            "`src/gone.rs` calls `old_call()` without checking its error",
            "something leaks a handle",
        ],
        &[],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let filed = world.store.list_tickets().unwrap();
    let bodies: Vec<&str> = filed[1..].iter().map(|t| t.body.as_str()).collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(bodies[0].starts_with("src/widget.rs:9:"), "{bodies:?}");
    assert!(bodies[1].starts_with("src/list.rs:9:"), "{bodies:?}");
    assert!(world.store.open_findings(ticket).unwrap().is_empty());
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    assert!(warning.contains("finding 1 not found on main"), "{warning}");
    assert!(
        warning.contains("elsewhere:0 not found on main"),
        "{warning}"
    );
    assert!(!warning.contains("finding 2"), "{warning}");
    // A citation with no line number is checked too, and one citing no file
    // is not shown to hold.
    assert!(warning.contains("finding 3 not found on main"), "{warning}");
    assert!(warning.contains("finding 4 not found on main"), "{warning}");
    assert!(
        warning.contains("elsewhere:2 not found on main"),
        "{warning}"
    );
    assert!(
        warning.contains("elsewhere:3 not found on main"),
        "{warning}"
    );
}

/// D-506-1 and review-rounds.md sections 1a-1b: a finding listed as
/// pre-existing takes the cause `older` whether or not a ticket is filed. A
/// text is checked on every quoted span (backticks, single or double
/// quotes) and on every file it cites: a second span, a quoted line or a
/// second file that main lacks keeps it from being filed.
#[test]
fn a_preexisting_finding_not_found_on_main_is_older_and_every_quote_and_file_is_checked() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .git
        .set_absent_on_main(&["old_call()", "let n = list[0];"]);
    world.git.set_not_on_main(&["src/gone.rs"]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: `parse()` calls `old_call()` without checking it",
            "src/widget.rs:4: 'let n = list[0];' panics on an empty list",
            "src/gone.rs leaks a handle; see src/other.rs",
            "src/widget.rs:4: `parse()` leaks a handle",
        ],
        &[],
        &[],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let filed = world.store.list_tickets().unwrap();
    assert_eq!(filed.len(), 2, "{filed:?}");
    assert!(
        filed[1].body.contains("`parse()` leaks"),
        "{}",
        filed[1].body
    );
    let causes: Vec<_> = world
        .store
        .findings(ticket)
        .unwrap()
        .into_iter()
        .map(|finding| finding.cause)
        .collect();
    assert_eq!(causes, [Cause::Older; 4]);
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    let warning = verified.payload["warning"].as_str().unwrap();
    for id in 1..=3 {
        assert!(
            warning.contains(&format!("finding {id} not found on main")),
            "{warning}"
        );
    }
    assert!(!warning.contains("finding 4"), "{warning}");
    assert_eq!(verified.payload["causes"]["1"], "older", "{verified:?}");
}

/// A missing, an empty and an over-long title each fall back: to `Review
/// finding in <path>` for text with a `path:line` prefix, to the text's
/// words cut at a word otherwise, within `title_max` characters, and the
/// verify is not failed.
#[test]
fn a_missing_empty_or_long_title_falls_back_within_the_limit() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let words = "the widget drops its fourth item whenever the list it was handed is \
                 already full and nobody is told (src/widget.rs)";
    let long = "é".repeat(81);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: the widget crashes on an empty list",
            words,
        ],
        &["src/list.rs:9-12: the list loses its last item", words],
        &[("2", ""), ("elsewhere:0", &long), ("elsewhere:1", "  ")],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let cut = "the widget drops its fourth item whenever the list it was handed is already…";
    assert_eq!(
        filed_titles(&world),
        [
            "Review finding in src/widget.rs",
            cut,
            "Review finding in src/list.rs",
            cut
        ]
    );
    assert!(cut.chars().count() <= 80);
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    assert!(verified.payload.get("warning").is_none(), "{verified:?}");
}

/// A `titles` key spelled ` 1 ` or `elsewhere:00` names its finding: its
/// title is used and no warning is recorded. A title with a carriage return
/// is not one line and falls back.
#[test]
fn a_title_key_is_read_whatever_its_spelling_and_a_title_is_one_line() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    verify_files(
        &world,
        &[
            "src/widget.rs:4: the widget crashes on an empty list",
            "src/gadget.rs:8: the gadget hangs",
        ],
        &["src/list.rs:9: the list loses its last item"],
        &[
            (" 1 ", "An empty widget no longer crashes"),
            ("2", "first\rsecond"),
            ("elsewhere:00", "A list keeps its last item"),
        ],
    );

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        filed_titles(&world),
        [
            "An empty widget no longer crashes",
            "Review finding in src/gadget.rs",
            "A list keeps its last item"
        ]
    );
    let verified = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|row| row.name == "verify.done")
        .unwrap();
    assert!(verified.payload.get("warning").is_none(), "{verified:?}");
}

/// An imported ticket keeps a title over `title_max`; its question pass
/// sends the filer a note naming the title as too long, and the build goes
/// on.
#[test]
fn an_imported_ticket_with_a_long_title_gets_a_note_naming_it() {
    let world = World::new();
    let title = "w".repeat(81);
    let new = NewTicket {
        github_issue: Some(IssueNumber(7)),
        repo: REPO.to_string(),
        title: title.clone(),
        body: "## Problem\n\nA.\n\n## After this\n\nB.\n\n## Done when\n\n- [ ] C.".to_string(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let ticket = world
        .store
        .new_ticket_by(Some("surveyor"), &new)
        .unwrap()
        .id;
    description_is(&world, Description::Ok, None);

    assert_eq!(world.run(ticket), done());

    assert!(world.job_kinds().contains(&JobKind::Build));
    let posts = posts_on(&world, ticket);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].addressee, "surveyor");
    // A notice that asks the filer to mend it, in no thread (t-697).
    assert_eq!(posts[0].topic, None);
    let body = &posts[0].body;
    assert!(body.contains(&title), "{body}");
    assert!(body.contains("title is too long: 81 characters"), "{body}");
    assert!(body.contains("limit of 80"), "{body}");
    assert!(!body.contains("## Problem"), "{body}");

    // A missing part and a long title go in one post.
    let new = NewTicket {
        github_issue: Some(IssueNumber(8)),
        ..new
    };
    let both = world
        .store
        .new_ticket_by(Some("surveyor"), &new)
        .unwrap()
        .id;
    description_is(&world, Description::After, None);
    assert_eq!(world.run(both), done());
    let posts = posts_on(&world, both);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(
        posts[0].body.contains("`## After this`"),
        "{}",
        posts[0].body
    );
    assert!(posts[0].body.contains("too long"), "{}", posts[0].body);
}

/// Each job's model and family are recorded when it starts, and a review is
/// sent the families recorded on the build and fix jobs.
#[test]
fn a_job_records_its_model_and_a_review_is_sent_the_authors() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_model(JobKind::Build, "example/builder", "builders");
    world
        .jobs
        .use_model(JobKind::Review, "example/reviewer", "reviewers");

    assert_eq!(drive(&world, ticket), Outcome::Done);

    let jobs = world.store.jobs(ticket).unwrap();
    let build = jobs.iter().find(|job| job.kind == JobKind::Build).unwrap();
    assert_eq!(build.model.as_deref(), Some("example/builder"));
    assert_eq!(build.family.as_deref(), Some("builders"));
    let review = jobs.iter().find(|job| job.kind == JobKind::Review).unwrap();
    assert_eq!(review.family.as_deref(), Some("reviewers"));
    let started = world.jobs.started();
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert_eq!(review.authors, ["builders"]);
}

/// An entry of `family` named `model` on provider `p-<family>`.
pub(super) fn entry(model: &str, family: &str) -> yard::ports::job_runner::live::Model {
    yard::ports::job_runner::live::Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("p-{family}"),
        quota_key: None,
        equal: false,
    }
}

/// The model recorded on the ticket's first job of `kind`.
fn model_of(world: &World, ticket: TicketId, kind: JobKind) -> Option<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter().find(|job| job.kind == kind)?.model
}

/// A build takes the list of the ticket's tier when it starts, and the pick
/// is recorded on the job's row and as `job.model_picked`.
#[test]
fn a_small_ticket_builds_on_the_small_list_and_a_deep_one_on_the_deep_list() {
    let world = World::new();
    for (tier, model) in [
        (Tier::Small, "a-small"),
        (Tier::Normal, "a-medium"),
        (Tier::Deep, "a-large"),
    ] {
        world
            .jobs
            .use_list(JobKind::Build, tier, vec![entry(model, "a")]);
    }
    let small = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(small, Tier::Small, "surveyor")
        .unwrap();
    let deep = world.ticket(TicketKind::Task, &[]);
    world.store.set_tier(deep, Tier::Deep, "surveyor").unwrap();

    assert_eq!(drive(&world, small), Outcome::Done);
    assert_eq!(drive(&world, deep), Outcome::Done);

    assert_eq!(
        model_of(&world, small, JobKind::Build).as_deref(),
        Some("a-small")
    );
    assert_eq!(
        model_of(&world, deep, JobKind::Build).as_deref(),
        Some("a-large")
    );
    let build = world.store.jobs(deep).unwrap();
    let build = build.iter().find(|job| job.kind == JobKind::Build).unwrap();
    assert_eq!(build.provider.as_deref(), Some("p-a"));
    let picked: Vec<_> = world
        .store
        .events(deep)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "job.model_picked")
        .collect();
    assert_eq!(picked.len(), 1, "{picked:?}");
    assert_eq!(
        picked[0].payload,
        serde_json::json!({
            "job": build.id.0, "model": "a-large", "provider": "p-a", "skipped": [],
            "revision": 1,
            "list": [{ "model": "a-large", "provider": "p-a" }],
            // A new author session: the question pass's ran on no model,
            // so the build cannot resume it (t-1083).
            "session": "new",
            "why": "model"
        })
    );
}

/// The tier is read at each job's start: a raise changes reviews, not fixes.
#[test]
fn a_ticket_raised_to_deep_after_its_build_fixes_on_normal_and_reviews_on_deep() {
    let world = World::new();
    for kind in [JobKind::Build, JobKind::Fix] {
        world
            .jobs
            .use_list(kind, Tier::Normal, vec![entry("a-medium", "a")]);
        world
            .jobs
            .use_list(kind, Tier::Deep, vec![entry("a-large", "a")]);
    }
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        world
            .jobs
            .use_list(kind, Tier::Normal, vec![entry("b-medium", "b")]);
        world
            .jobs
            .use_list(kind, Tier::Deep, vec![entry("b-large", "b")]);
    }
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_changed_paths(&["README.md"]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's diff is what touches the deep path.
    let built = |kind: JobKind| {
        if kind == JobKind::Build {
            world.git.set_changed_paths(&["yard/src/store/mod.rs"]);
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &built,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().deep_paths = vec!["yard/src/store".to_string()];

    drive_with(&world, &conductor, ticket);

    let raised = world.store.events(ticket).unwrap();
    assert!(raised.iter().any(|event| event.name == "tier.raised"));

    assert_eq!(
        model_of(&world, ticket, JobKind::Build).as_deref(),
        Some("a-medium")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Fix).as_deref(),
        Some("a-medium")
    );
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        assert_eq!(
            model_of(&world, ticket, kind).as_deref(),
            Some("b-large"),
            "{kind:?}"
        );
    }
}

#[test]
fn raised_small_and_role_set_deep_keep_their_build_and_fix_tiers() {
    for (tier, expected) in [(Tier::Small, "a-small"), (Tier::Deep, "a-large")] {
        let world = World::new();
        for kind in [JobKind::Build, JobKind::Fix] {
            world
                .jobs
                .use_list(kind, Tier::Small, vec![entry("a-small", "a")]);
            world
                .jobs
                .use_list(kind, Tier::Deep, vec![entry("a-large", "a")]);
        }
        world
            .jobs
            .use_list(JobKind::Review, Tier::Deep, vec![entry("b-large", "b")]);
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.store.set_tier(ticket, tier, "surveyor").unwrap();
        world.jobs.script(
            JobKind::Review,
            JobState::Succeeded,
            JobOutput::Review {
                blocks_main: Vec::new(),
                findings: vec![("A defect".to_string(), Cause::Implementation)],
                notes: Vec::new(),
            },
        );
        world.git.set_changed_paths(&["yard/src/store/test.rs"]);
        let mut conductor = world.conductor("lane-a");
        conductor.repo_mut().deep_paths = vec!["yard/src/store".to_string()];
        drive_with(&world, &conductor, ticket);
        assert!(
            world
                .store
                .events(ticket)
                .unwrap()
                .iter()
                .any(|e| e.name == "tier.raised")
        );
        for kind in [JobKind::Build, JobKind::Fix] {
            assert_eq!(
                model_of(&world, ticket, kind).as_deref(),
                Some(expected),
                "{tier:?} {kind:?}"
            );
        }
        assert_eq!(
            model_of(&world, ticket, JobKind::Review).as_deref(),
            Some("b-large")
        );
    }
}

#[test]
fn a_deep_path_in_a_diagnosis_does_not_raise_the_build() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Deep, vec![entry("a-large", "a")]);
    let ticket = world.ticket(TicketKind::Bug, &[]);
    world.git.set_changed_paths(&["README.md"]);
    let diagnosed = |kind: JobKind| {
        if kind == JobKind::Diagnose {
            world.git.set_changed_paths(&["yard/src/store/test.rs"]);
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &diagnosed,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.repo_mut().deep_paths = vec!["yard/src/store".to_string()];
    drive_with(&world, &conductor, ticket);
    let jobs = world.store.jobs(ticket).unwrap();
    let build = jobs.iter().find(|job| job.kind == JobKind::Build).unwrap();
    let events = world.store.events(ticket).unwrap();
    let raised = events.iter().position(|e| e.name == "tier.raised");
    let picked = events
        .iter()
        .position(|e| e.name == "job.model_picked" && e.payload["job"] == build.id.0);
    assert!(
        raised.unwrap() < picked.unwrap(),
        "raised at {raised:?}, build picked at {picked:?}"
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Build).as_deref(),
        Some("a-medium")
    );
}

/// A review skips an entry of the build's family and takes the next; a fix
/// takes the build's family when it is second on the list.
#[test]
fn a_review_skips_the_builds_family_and_a_fix_keeps_it() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let reviews = vec![entry("a-2", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Review, Tier::Normal, reviews);
    let fixes = vec![entry("c-1", "c"), entry("a-3", "a")];
    world.jobs.use_list(JobKind::Fix, Tier::Normal, fixes);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert_eq!(
        model_of(&world, ticket, JobKind::Review).as_deref(),
        Some("b-1")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Fix).as_deref(),
        Some("a-3")
    );
    let events = world.store.events(ticket).unwrap();
    let skipped: Vec<_> = events
        .iter()
        .filter(|event| event.name == "job.model_picked")
        .map(|event| {
            (
                event.payload["model"].clone(),
                event.payload["skipped"].clone(),
            )
        })
        .collect();
    assert!(
        skipped.contains(&(
            serde_json::json!("b-1"),
            serde_json::json!([{"model": "a-2", "why": "family a wrote the change"}])
        )),
        "{skipped:?}"
    );
    assert!(
        skipped.contains(&(
            serde_json::json!("a-3"),
            serde_json::json!([{"model": "c-1", "why": "not the build's family a"}])
        )),
        "{skipped:?}"
    );
}

/// With no entry the family rules allow, the pass waits on `quota:<step>`
/// (models.md section 4; F-1210, F-1215), naming the families that wrote the
/// change: no park, and no job left unfinished.
#[test]
fn a_list_the_family_rules_leave_empty_is_a_wait_not_a_park() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("a-2", "a")]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive(&world, ticket);
    let Outcome::Wait {
        on: Wait::Quota(JobKind::Review, out),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(out, &["family a wrote the change".to_string()]);
    assert_eq!(holders_of(&world, "quota:review"), Some(vec![ticket]));
    let open = world.store.open_conditions().unwrap();
    assert_eq!(
        open[0].detail.as_deref(),
        Some(format!("Out: family a wrote the change ({ticket}).").as_str())
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(jobs.iter().all(|job| job.state.is_some()), "{jobs:?}");
    assert!(
        !world
            .jobs
            .started()
            .iter()
            .any(|spec| spec.kind == JobKind::Review)
    );
}

/// An entry of `family` named `model` whose `harness` is `harness`.
fn on_harness(model: &str, family: &str, harness: &str) -> yard::ports::job_runner::live::Model {
    yard::ports::job_runner::live::Model {
        harness: Some(harness.to_string()),
        ..entry(model, family)
    }
}

/// move.md section 9: every job of a ticket marked `not-harness:<name>`,
/// its review included, skips that harness's entries; with none left the
/// ticket parks `host_fit`, the park naming the marks (models.md M6).
#[test]
fn a_not_harness_mark_keeps_every_job_off_that_harness_and_parks_with_none_left() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![
            on_harness("c-1", "c", "fiber"),
            on_harness("d-1", "d", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(
        model_of(&world, ticket, JobKind::Build).as_deref(),
        Some("b-1")
    );
    assert_eq!(
        model_of(&world, ticket, JobKind::Review).as_deref(),
        Some("d-1")
    );

    let both = world.ticket(TicketKind::Task, &[]);
    for harness in ["fiber", "codex"] {
        world
            .store
            .set_not_harness(both, harness, false, "surveyor")
            .unwrap();
    }
    let outcome = drive(&world, both);
    let Outcome::Park(report) = &outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::HostFit);
    assert!(
        report
            .seen
            .contains("a-1 (the ticket is marked not-harness:fiber)"),
        "{}",
        report.seen
    );
    assert!(world.record(both).contains(&"parked".to_string()));
    assert!(world.store.open_conditions().unwrap().is_empty());
}

/// models.md M6: a pass on a host that refuses one entry's harness, with the
/// ticket's marks passing over the rest, parks `host_fit`: the park names the
/// host and the harness, frees the ticket's lane, and opens no wait.
#[test]
fn a_pass_with_every_entry_refused_or_marked_off_parks_host_fit_and_frees_its_lane() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "claude"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    world.jobs.refuse_harness(&["claude"]);
    let lane = world.conductor("run@mac");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_host_mark(ticket, Some("mac"), "surveyor")
        .unwrap();
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();

    let outcome = drive_with(&world, &lane, ticket);
    let Outcome::Park(report) = &outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::HostFit);
    assert!(report.seen.contains("host mac"), "{}", report.seen);
    assert!(
        report
            .seen
            .contains("a-1 (this host refuses harness claude)"),
        "{}",
        report.seen
    );
    assert!(world.record(ticket).contains(&"parked".to_string()));
    assert!(!yard::dispatcher::takes_lane(&world.store, ticket).unwrap());
    assert!(world.store.open_conditions().unwrap().is_empty());
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(jobs.iter().all(|job| job.state.is_some()), "{jobs:?}");
}

/// models.md M6: with one entry refused and the other out of quota, the
/// pass waits on quota: a mixed case is a section 4 wait, not a park.
#[test]
fn a_pass_with_one_entry_out_of_quota_and_the_rest_refused_waits() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "claude"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    world.jobs.refuse_harness(&["claude"]);
    world
        .store
        .quota_depleted("p-b", Timestamp(10_000_000))
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;
    assert!(
        matches!(
            &outcome,
            Outcome::Wait {
                on: Wait::Quota(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// A job a pass started on an entry and left with its inputs written, before
/// any supervisor took them, is discarded once the ticket is marked off that
/// entry's harness: the next pass reserves another job on an entry the mark
/// allows, not the saved order.
#[test]
fn a_saved_launch_order_on_a_harness_now_marked_off_is_discarded() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The pass picks a-1, writes its start, and dies before the runner
    // takes the job.
    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let left = world.store.jobs(ticket).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].model.as_deref(), Some("a-1"));

    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed), "{jobs:?}");
    assert!(
        jobs[0]
            .log
            .as_deref()
            .is_some_and(|log| log.contains("discarded")),
        "{jobs:?}"
    );
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_ne!(questions[0].key, questions[1].key);
    assert_eq!(questions[1].model.as_deref(), Some("b-1"));
}

/// The saved order's entry may sit after the one the new pick takes: the
/// list is [codex, fiber]; a pass picks fiber while codex is marked off and
/// dies, then codex is cleared and fiber marked. The new pick takes codex and
/// passes over nothing before it, yet the saved fiber order is discarded.
#[test]
fn a_saved_launch_order_after_the_entry_now_chosen_is_discarded_when_marked_off() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "codex"),
            on_harness("b-1", "b", "fiber"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_not_harness(ticket, "codex", false, "surveyor")
        .unwrap();
    world.jobs.fail_next_start(false);
    assert!(world.conductor("lane-a").run(ticket).is_err());
    let left = world.store.jobs(ticket).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].model.as_deref(), Some("b-1"));

    world
        .store
        .set_not_harness(ticket, "codex", true, "surveyor")
        .unwrap();
    world
        .store
        .set_not_harness(ticket, "fiber", false, "surveyor")
        .unwrap();
    assert_eq!(world.run(ticket), done());
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs[0].state, Some(JobState::Failed), "{jobs:?}");
    assert!(
        jobs[0]
            .log
            .as_deref()
            .is_some_and(|log| log.contains("discarded")),
        "{jobs:?}"
    );
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_eq!(questions[1].model.as_deref(), Some("a-1"));
}

/// A mark set after the pass read the ticket's marks and before the job's
/// start is recorded is read again in the start's transaction: the job is not
/// started on the harness the mark bars; the next pick takes the other entry.
#[test]
fn a_mark_set_between_the_pick_and_the_start_keeps_the_job_off_that_harness() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Questions,
        Tier::Normal,
        vec![
            on_harness("a-1", "a", "fiber"),
            on_harness("b-1", "b", "codex"),
        ],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let marked = Cell::new(false);
    let before = |kind: JobKind| {
        if kind == JobKind::Questions && !marked.replace(true) {
            world
                .store
                .set_not_harness(ticket, "fiber", false, "surveyor")
                .unwrap();
        }
    };
    let jobs = EditAtPick {
        inner: &world.jobs,
        before: &before,
        die_at_start: &Cell::new(None),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(marked.get());
    let jobs = world.store.jobs(ticket).unwrap();
    let questions: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 2, "{jobs:?}");
    assert_eq!(questions[0].state, Some(JobState::Failed), "{jobs:?}");
    assert_eq!(questions[1].model.as_deref(), Some("b-1"));
    let started = world.jobs.started();
    let questions: Vec<_> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Questions)
        .collect();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].not_harness, ["fiber"]);
}

/// A ticket at the CI wait on `c1`, its PR now conflicting with main.
pub(super) fn conflicting_at_ci_wait(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    conflict_on(world, "c1");
    ticket
}

/// GitHub shows PR 1 at `head`, conflicting with main and so with no checks.
pub(super) fn conflict_on(world: &World, head: &str) {
    let mut snapshot = FakeCodeHost::snapshot(&sha(head), CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = Mergeable::Conflicting;
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
}

#[test]
fn a_pr_that_conflicts_at_the_ci_wait_gets_main_merged_and_ships_the_new_head() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let before = world.record(ticket).len();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    // GitHub still shows c1 after the push of the merge: a wait.
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);

    let green = FakeCodeHost::snapshot(&sha("m1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

#[test]
fn a_merge_of_main_made_by_a_pass_that_died_is_recorded_once_and_shipped() {
    let world = World::new();
    let ticket = conflicting_at_ci_wait(&world);
    let before = world.record(ticket).len();
    // The pass merged main as m1 and died before its event: git now says
    // there is nothing to merge.
    world.git.merge_main_by_hand(sha("m1"));

    world.run(ticket);
    assert_eq!(
        world.record(ticket)[before..],
        ["wait_ci.merged_main", "check.done", "push.done"]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
}

/// Merging main conflicts in `src/widget.rs`, against main commit `main1`.
pub(super) fn conflict_in_widget(world: &World) {
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });
}

/// The names in the record from `merge.repair_started` on.
pub(super) fn from_repair(world: &World, ticket: TicketId) -> Vec<String> {
    let record = world.record(ticket);
    let start = record
        .iter()
        .position(|name| name == "merge.repair_started")
        .expect("a merge.repair_started");
    record[start..].to_vec()
}

#[test]
fn a_conflict_merging_main_at_the_ci_wait_is_repaired_by_a_fix_job_and_the_ticket_merges() {
    let world = World::publish_first();
    let ticket = conflicting_at_ci_wait(&world);
    conflict_in_widget(&world);

    // The fix job finishes the merge as c2; it is checked and pushed, and
    // GitHub still shows c1: a wait.
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        from_repair(&world, ticket),
        [
            "merge.repair_started",
            "merge.repaired",
            "merge.resolved",
            "check.done",
            "push.done"
        ]
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    assert_eq!(
        fixes[0].conflict,
        Some(MergeConflict {
            main: sha("main1"),
            files: vec!["src/widget.rs".to_string()],
            generated: Vec::new(),
        })
    );
    let events = world.store.events(ticket).unwrap();
    let repaired = events.iter().find(|e| e.name == "merge.repaired").unwrap();
    assert_eq!(repaired.payload["main"], "main1");
    assert_eq!(repaired.payload["commit"], "c2");
    assert_eq!(
        repaired.payload["files"],
        serde_json::json!(["src/widget.rs"])
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);

    // The PR body says which review rule applies to the repaired head: set
    // at the repair, and again at the push that follows.
    let bodies = world.code_host.bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(bodies[0].0, PrNumber(1));
    assert!(
        bodies[0].1.starts_with("It should hold three items."),
        "{}",
        bodies[0].1
    );
    assert!(bodies[0].1.contains("src/widget.rs"), "{}", bodies[0].1);
    assert!(
        bodies[0]
            .1
            .contains("one review of the resolution reads it on c2"),
        "{}",
        bodies[0].1
    );

    let green = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
}

/// models.md section 3, "Equal entries": the start takes the equal with the
/// higher pace, and `job.model_picked` records the paces it compared. A pick
/// between unmarked entries records none.
#[test]
fn a_pick_among_equals_records_the_paces_it_compared() {
    const WEEK: i64 = 7 * 24 * 60;
    let world = World::new();
    let now = 1_000;
    let reading = |provider: &str, left, to_run: i64| yard::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(left),
        resets_at: Some(Timestamp(now + WEEK * 60_000 * to_run / 100)),
        at: Timestamp(now),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    };
    let feed = [
        reading("p-a", 50, 100),
        reading("p-a#weekly", 50, 100),
        reading("p-b", 90, 60),
        reading("p-b#weekly", 90, 60),
    ];
    world.store.set_feed_readings(&feed).unwrap();
    let equal = yard::ports::job_runner::live::Model {
        equal: true,
        ..entry("b-1", "b")
    };
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a"), equal]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.run(ticket);

    let picked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "job.model_picked" && event.payload["model"] == "b-1")
        .expect("the build ran on the equal with more to spare");
    assert_eq!(
        picked.payload["paces"],
        serde_json::json!([
            {"model": "a-1", "pace_pct": 50},
            {"model": "b-1", "pace_pct": 150},
        ])
    );
    assert_eq!(picked.payload["skipped"][0]["model"], "a-1");
}
