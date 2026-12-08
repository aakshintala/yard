//! The stand-up and the ledger (roles.md section 4; ticket R20), through
//! the engine: two moved roles, `flywheel` the chair and `surveyor`.

use super::*;
use crate::store::{FigureOf, Outcome, Post};

const OTHER: &str = "surveyor";

/// A harness where `flywheel` and `surveyor` both activate, with `extra`
/// added to surveyor's table.
fn two(extra: &str) -> Harness {
    build(&format!(
        "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n{extra}"
    ))
}

/// Writes from here on are `id`'s, as a call under its token is; none
/// with `None`.
fn acting(h: &mut Harness, id: Option<(i64, &str)>) {
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare).without_activation();
    h.store = match id {
        Some((id, role)) => store.with_activation(id, role),
        None => store,
    };
}

/// Each role has run once, so its `improve` run comes due.
fn first_runs(h: &Harness) {
    for role in [ROLE, OTHER] {
        h.post("owner", role, PostKind::Note, None);
    }
    h.tick();
    h.tick();
}

/// The day turns: both `improve` runs start, held running. Returns them,
/// flywheel's first.
fn improve_runs(h: &Harness) -> (i64, i64) {
    h.jobs.hold(true);
    h.clock.advance(DAY);
    h.tick();
    let runs: Vec<Activation> = h
        .rows()
        .into_iter()
        .filter(|row| row.subject == "improve" && row.state == ActivationState::Running)
        .collect();
    let find = |role: &str| runs.iter().find(|row| row.role == role).unwrap().id;
    (find(ROLE), find(OTHER))
}

/// `role`'s `improve` run `run` proposes an `always` lesson with `text`
/// through `yard lesson add`, and posts its report. Returns the change.
fn propose(h: &mut Harness, run: i64, role: &str, text: &str) -> i64 {
    acting(h, Some((run, role)));
    let output = yard(
        h,
        &[
            "lesson",
            "add",
            "--role",
            role,
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            &format!("A-{run}"),
            "--text",
            text,
        ],
    );
    let change = output.value["id"].as_i64().unwrap();
    let report = NewPost {
        sender: role.to_string(),
        addressee: Some(role.to_string()),
        kind: PostKind::Report,
        ticket: None,
        reply_to: None,
        body: format!("Proposed LC-{change}."),
    };
    h.store.new_post(&report).unwrap();
    acting(h, None);
    change
}

fn yard(h: &Harness, args: &[&str]) -> crate::cli::Output {
    use clap::Parser;
    let args = ["yard", "--config", "unused.toml"]
        .into_iter()
        .chain(args.iter().copied());
    let cli = crate::cli::Cli::try_parse_from(args).unwrap();
    crate::cli::execute_store(&cli.command, &h.store, &h.config, &mut std::io::empty()).unwrap()
}

/// A reply in topic `root` by `role`.
fn reply(h: &Harness, role: &str, root: i64, body: &str) -> Result<i64, crate::store::StoreError> {
    let new = NewPost {
        sender: role.to_string(),
        addressee: None,
        kind: PostKind::Reply,
        ticket: None,
        reply_to: Some(root),
        body: body.to_string(),
    };
    h.store
        .new_post_headed(&new, &[], &[], Some("A stand-up reply"))
        .map(|post| post.id)
}

/// The open stand-up's root.
fn root(h: &Harness) -> Post {
    let id: i64 = h
        .rows()
        .iter()
        .filter(|row| row.standup.is_some() && row.subject.starts_with("topic:"))
        .map(|row| row.subject["topic:".len()..].parse().unwrap())
        .next()
        .expect("a stand-up activation");
    h.store.post(id).unwrap()
}

/// The `always` lessons the role's next brief carries: an owner's note to
/// it starts one.
fn next_brief(h: &Harness, role: &str) -> String {
    h.jobs.hold(true);
    h.post("owner", role, PostKind::Note, None);
    h.tick();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    h.jobs.hold(false);
    h.tick();
    brief
}

/// Both runs propose and report, then end; the stand-up opens. Returns
/// flywheel's change, surveyor's change and the root.
fn opened(h: &mut Harness) -> (i64, i64, Post) {
    first_runs(h);
    let (fly, sur) = improve_runs(h);
    let mine = propose(h, fly, ROLE, "beta: the chair's lesson");
    let theirs = propose(h, sur, OTHER, "alpha: surveyor's lesson");
    // The proposals change no lesson.
    assert!(h.store.lessons(None, false).unwrap().is_empty());
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(fly).end_reason, Some(EndReason::Settled));
    assert_eq!(h.row(fly).standup, h.row(sur).standup);
    h.jobs.hold(true);
    h.tick();
    let root = root(h);
    (mine, theirs, root)
}

#[test]
fn the_improve_runs_start_at_one_tick_and_their_lesson_commands_are_proposals() {
    let mut h = two("");
    first_runs(&h);
    let (fly, sur) = improve_runs(&h);
    let (a, b) = (h.row(fly), h.row(sur));
    assert_eq!(a.queued_at, b.queued_at);
    assert!(a.standup.is_some() && a.standup == b.standup);
    let change = propose(&mut h, fly, ROLE, "a fact");
    let row = h.store.lesson_change(change).unwrap();
    assert_eq!((row.state.as_str(), row.standup), ("proposed", None));
    assert!(h.store.lessons(Some(ROLE), true).unwrap().is_empty());
}

#[test]
fn an_objected_lesson_is_in_no_brief_after_the_close_and_an_unobjected_one_is() {
    let mut h = two("");
    let (mine, theirs, root) = opened(&mut h);
    // The root: each report whole, each change with its id, the figures.
    for needed in [
        format!("Proposed LC-{mine}."),
        format!("LC-{theirs} {OTHER} add a fact lesson"),
        "## Figures, the last 24 hours".to_string(),
        "median_claim_to_merge_hours".to_string(),
        "parks_per_day".to_string(),
    ] {
        assert!(root.body.contains(&needed), "{needed}\n{}", root.body);
    }
    assert_eq!(root.sender, "yardd");
    // One stand-up activation, for each role but the chair.
    let started: Vec<Activation> = h
        .rows()
        .into_iter()
        .filter(|row| row.subject == format!("topic:{}", root.id))
        .collect();
    let [first] = started.as_slice() else {
        panic!("{started:?}")
    };
    assert_eq!(first.role, OTHER);
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(brief.contains("## The stand-up"), "{brief}");
    assert!(
        brief.contains("Ending with no write is the usual end"),
        "{brief}"
    );
    // Surveyor objects to the chair's change.
    reply(
        &h,
        OTHER,
        root.id,
        &format!("OBJECTION LC-{mine}\nToo broad."),
    )
    .unwrap();
    // The objection starts the proposer once to answer.
    let answer = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.standup.is_some() && row.subject != "improve")
        .unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first.id).end_reason, Some(EndReason::Settled));
    h.tick();
    assert_eq!(h.row(answer.id).end_reason, Some(EndReason::Settled));
    // Then the objector once to withdraw or hold, and no more.
    let turns = |h: &Harness, role: &str| {
        h.rows()
            .iter()
            .filter(|row| row.role == role && row.subject == format!("topic:{}", root.id))
            .count()
    };
    assert_eq!(turns(&h, OTHER), 2);
    h.tick();
    h.tick();
    // The chair's own turn comes once the others have ended: its answer
    // and its turn are its two.
    assert_eq!((turns(&h, OTHER), turns(&h, ROLE)), (2, 2));
    // The chair closes: the objected change is dropped, the other applied.
    h.store.close_topic(root.id, ROLE, None).unwrap();
    assert_eq!(h.store.lesson_change(mine).unwrap().state, "dropped");
    assert_eq!(h.store.lesson_change(theirs).unwrap().state, "applied");
    assert!(!next_brief(&h, ROLE).contains("beta: the chair's lesson"));
    assert!(next_brief(&h, OTHER).contains("alpha: surveyor's lesson"));
    // The dropped change is in the proposer's next improve brief.
    h.clock.advance(DAY);
    h.jobs.hold(true);
    h.tick();
    let improve: Vec<String> = h
        .jobs
        .started()
        .into_iter()
        .map(|spec| spec.brief)
        .filter(|brief| brief.starts_with("## How a self-improvement run works"))
        .filter(|brief| brief.contains("Dropped at stand-up SU-"))
        .collect();
    let [brief] = improve.as_slice() else {
        panic!("one improve brief lists a dropped change: {improve:?}")
    };
    assert!(brief.contains(&format!("LC-{mine} {ROLE}")), "{brief}");
    assert!(brief.contains(&format!("{OTHER} objected")), "{brief}");
}

#[test]
fn a_withdrawn_objection_lets_the_change_apply() {
    let mut h = two("");
    let (mine, _, root) = opened(&mut h);
    reply(
        &h,
        OTHER,
        root.id,
        &format!("OBJECTION LC-{mine}\nToo broad."),
    )
    .unwrap();
    // Only the objector withdraws, and an objection is made once.
    assert!(reply(&h, ROLE, root.id, &format!("WITHDRAWN LC-{mine}")).is_err());
    assert!(reply(&h, OTHER, root.id, &format!("OBJECTION LC-{mine}")).is_err());
    reply(&h, OTHER, root.id, &format!("WITHDRAWN LC-{mine}\nFair.")).unwrap();
    h.store.close_topic(root.id, ROLE, None).unwrap();
    assert_eq!(h.store.lesson_change(mine).unwrap().state, "applied");
    assert!(next_brief(&h, ROLE).contains("beta: the chair's lesson"));
}

#[test]
fn a_role_that_writes_nothing_ends_settled_and_the_chair_starts_after() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let [first] = h
        .rows()
        .into_iter()
        .filter(|row| row.subject == format!("topic:{}", root.id))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first.id).end_reason, Some(EndReason::Settled));
    // The chair's runs once the others have ended.
    h.jobs.hold(true);
    h.tick();
    let chair = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.subject == format!("topic:{}", root.id))
        .unwrap();
    assert_eq!(chair.state, ActivationState::Running);
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(brief.contains("You chair stand-up"), "{brief}");
    // Only the chair closes.
    assert!(h.store.close_topic(root.id, OTHER, None).is_err());
}

#[test]
fn the_chair_starts_after_standup_wait_minutes_though_another_still_runs() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let chair_runs = |h: &Harness| {
        h.rows()
            .iter()
            .any(|row| row.role == ROLE && row.subject == format!("topic:{}", root.id))
    };
    h.tick();
    assert!(!chair_runs(&h));
    h.clock.advance(Duration::from_secs(30 * 60));
    h.tick();
    assert!(chair_runs(&h));
}

#[test]
fn a_missing_roles_changes_are_in_the_next_standup() {
    let mut h = two("");
    first_runs(&h);
    let (fly, sur) = improve_runs(&h);
    let late = propose(&mut h, fly, ROLE, "late lesson");
    propose(&mut h, sur, OTHER, "on time");
    // Surveyor's run ends; flywheel's still runs an hour later.
    h.store.stop_activation(sur).unwrap();
    h.tick();
    h.clock.advance(Duration::from_secs(61 * 60));
    h.tick();
    let first = root(&h);
    assert!(
        first
            .body
            .contains(&format!("Missing: {ROLE}, whose run has not ended")),
        "{}",
        first.body
    );
    assert!(
        !first.body.contains(&format!("LC-{late}")),
        "{}",
        first.body
    );
    h.store.close_topic(first.id, ROLE, None).unwrap();
    assert_eq!(h.store.lesson_change(late).unwrap().state, "proposed");
    // Its run ends; the next stand-up carries its change.
    h.jobs.hold(false);
    h.tick();
    h.clock.advance(DAY);
    h.tick();
    h.clock.advance(Duration::from_secs(61 * 60));
    h.tick();
    let second: Post = h
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "all",
            after: first.id,
            kind: Some(PostKind::Note),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .find(|post| post.sender == "yardd" && post.body.starts_with("Stand-up"))
        .unwrap();
    assert!(
        second.body.contains(&format!("LC-{late}")),
        "{}",
        second.body
    );
}

#[test]
fn with_one_moved_role_there_is_no_standup_and_changes_apply_at_the_runs_end() {
    let mut h = harness("");
    h.post("owner", ROLE, PostKind::Note, None);
    h.tick();
    h.tick();
    h.jobs.hold(true);
    h.clock.advance(DAY);
    let [run] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).standup, None);
    let change = propose(&mut h, run, ROLE, "alone");
    assert!(h.store.lessons(Some(ROLE), false).unwrap().is_empty());
    h.jobs.hold(false);
    h.tick();
    h.tick();
    assert_eq!(h.store.lesson_change(change).unwrap().state, "applied");
    let [lesson] = h
        .store
        .lessons(Some(ROLE), false)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(
        (lesson.text.as_str(), lesson.activation),
        ("alone", Some(run))
    );
    assert!(h.rows().iter().all(|row| row.standup.is_none()));
}

#[test]
fn the_ledger_has_a_row_per_change_only_the_chair_measures_and_too_few_comes_due_again() {
    let mut h = two("");
    let (mine, theirs, root) = opened(&mut h);
    let entries = h.store.ledger(false, None).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.lesson_change)
            .collect::<Vec<_>>(),
        vec![Some(mine), Some(theirs)]
    );
    assert!(entries.iter().all(|entry| entry.state == "proposed"));
    let entry = entries[1].id;
    let of = FigureOf::default();
    // Only the chair, only a listed figure.
    assert!(
        h.store
            .ledger_measure(entry, OTHER, "activations", &of, None)
            .is_err()
    );
    assert!(
        h.store
            .ledger_measure(entry, ROLE, "vibes", &of, None)
            .is_err()
    );
    let repo = FigureOf {
        repo: Some("acme/widgets".to_string()),
        reason: Some("questions".to_string()),
        ..FigureOf::default()
    };
    assert!(
        h.store
            .ledger_measure(entry, ROLE, "activations", &repo, None)
            .is_err()
    );
    h.store
        .ledger_measure(entries[0].id, ROLE, "parks_per_day", &repo, Some(1))
        .unwrap();
    let measured = h
        .store
        .ledger_measure(entry, ROLE, "activations", &of, Some(1))
        .unwrap();
    assert_eq!(measured.role.as_deref(), Some(OTHER));
    assert!(measured.value_then.is_some());
    // The close sets each row's state; a dropped row is never due.
    reply(&h, OTHER, root.id, &format!("OBJECTION LC-{mine}")).unwrap();
    h.store.close_topic(root.id, ROLE, None).unwrap();
    let states: Vec<String> = h
        .store
        .ledger(false, None)
        .unwrap()
        .into_iter()
        .map(|entry| entry.state)
        .collect();
    assert_eq!(states, ["dropped", "applied"]);
    // Not due before check_after; then due, with the figure then and now.
    assert!(
        h.store
            .ledger_outcome(entry, ROLE, Outcome::Helped, "x")
            .is_err()
    );
    h.clock.advance(DAY);
    let [due] = h.store.ledger(true, None).unwrap().try_into().unwrap();
    assert_eq!(due.id, entry);
    let line = h.store.due_line(&due).unwrap();
    assert!(line.contains("activations of surveyor then"), "{line}");
    assert!(line.contains(", now "), "{line}");
    assert!(
        h.store
            .ledger_outcome(entry, OTHER, Outcome::TooFew, "few")
            .is_err()
    );
    h.store
        .ledger_outcome(entry, ROLE, Outcome::TooFew, "two events")
        .unwrap();
    assert!(h.store.ledger(true, None).unwrap().is_empty());
    h.clock.advance(DAY);
    assert_eq!(h.store.ledger(true, None).unwrap().len(), 1);
    // A due entry is in the next stand-up's root with its figure then and now.
    h.jobs.hold(false);
    h.tick();
    h.tick();
    h.jobs.hold(true);
    h.tick();
    h.jobs.hold(false);
    h.tick();
    h.tick();
    let next = h
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "all",
            after: root.id,
            kind: Some(PostKind::Note),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .find(|post| post.sender == "yardd" && post.body.starts_with("Stand-up"))
        .unwrap();
    assert!(
        next.body.contains(&format!("LE-{entry} ")) && next.body.contains(", now "),
        "{}",
        next.body
    );
}

#[test]
fn the_summary_is_one_report_to_owner_of_at_most_600_bytes_from_the_chair() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let chair = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.subject == format!("topic:{}", root.id))
        .unwrap();
    acting(&mut h, Some((chair.id, ROLE)));
    let summary = |h: &Harness, body: String| {
        let new = NewPost {
            sender: ROLE.to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Report,
            ticket: None,
            reply_to: None,
            body,
        };
        h.store
            .new_post_headed(&new, &[], &[], Some("The stand-up"))
    };
    assert!(summary(&h, "x".repeat(601)).is_err());
    let post = summary(&h, "One lesson applied, one dropped.".to_string()).unwrap();
    assert!(summary(&h, "again".to_string()).is_err());
    // It opens no topic, so the owner owes nothing.
    assert!(h.store.topic(post.id).is_err());
    acting(&mut h, None);
}

#[test]
fn the_cost_table_counts_the_standups_tokens_apart_from_the_improve_runs() {
    let mut h = two("");
    h.jobs.use_usage(Usage {
        input_tokens: Some(10),
        output_tokens: Some(1),
        ..Usage::default()
    });
    let (_, _, _) = opened(&mut h);
    h.jobs.hold(false);
    h.tick();
    let [today] = h.store.cost_days(&[OTHER], 1).unwrap().try_into().unwrap();
    assert_eq!((today.improve_tokens, today.standup_tokens), (11, 11));
}

#[test]
fn a_standup_token_permits_a_reply_in_its_topic_and_refuses_unpark() {
    use clap::Parser;
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let standup = h.store.standup_of_topic(root.id).unwrap().unwrap();
    let refused = |role: &str, args: &[&str]| {
        let args = ["yard", "--config", "unused.toml"]
            .into_iter()
            .chain(args.iter().copied());
        let cli = crate::cli::Cli::try_parse_from(args).unwrap();
        crate::standup::refusal(&h.store, role, standup, &cli.command)
    };
    let id = root.id.to_string();
    let reply = [
        "post",
        "--from",
        OTHER,
        "--kind",
        "reply",
        "--reply-to",
        &id,
        "--text",
        "x",
    ];
    assert_eq!(refused(OTHER, &reply), None);
    assert_eq!(refused(OTHER, &["read", "--topic", &id]), None);
    for args in [
        &["unpark", "t-1", "--by", OTHER, "--note", "go"][..],
        &["ledger", "measure", "LE-1", "--figure", "activations"],
        &["close", &id, "--by", OTHER],
        &[
            "post", "--from", OTHER, "--to", "owner", "--kind", "report", "--text", "x",
        ],
        &["lesson", "retire", "1", "--why", "x", "--evidence", "A-1"],
    ] {
        assert!(refused(OTHER, args).is_some(), "{args:?}");
    }
    // The chair's token also takes the ledger, the summary and the close.
    for args in [
        &["ledger", "measure", "LE-1", "--figure", "activations"][..],
        &["close", &id, "--by", ROLE],
        &[
            "post", "--from", ROLE, "--to", "owner", "--kind", "report", "--text", "x",
        ],
    ] {
        assert_eq!(refused(ROLE, args), None, "{args:?}");
    }
    assert!(refused(ROLE, &["unpark", "t-1", "--by", ROLE, "--note", "go"]).is_some());
    // A reply elsewhere is refused.
    let other = h.post("owner", ROLE, PostKind::Note, None).to_string();
    let elsewhere = [
        "post",
        "--from",
        OTHER,
        "--kind",
        "reply",
        "--reply-to",
        &other,
        "--text",
        "x",
    ];
    assert!(refused(OTHER, &elsewhere).is_some());
}

#[test]
fn a_chair_with_no_activations_has_yardd_close_the_standup_where_its_turn_would_start() {
    let mut h = two(
        "\n[roles.switchyard]\nactivations = false\n\n[roles]\nstandup_chair = \"switchyard\"\n",
    );
    let (mine, theirs, root) = opened(&mut h);
    // Each moved role reads it: the chair is not one of them.
    let readers = |h: &Harness| {
        h.rows()
            .iter()
            .filter(|row| row.subject == format!("topic:{}", root.id))
            .count()
    };
    assert_eq!(readers(&h), 2);
    h.jobs.hold(false);
    h.tick();
    h.tick();
    assert!(!h.store.topic(root.id).unwrap().open);
    assert_eq!(h.store.lesson_change(mine).unwrap().state, "applied");
    assert_eq!(h.store.lesson_change(theirs).unwrap().state, "applied");
}
