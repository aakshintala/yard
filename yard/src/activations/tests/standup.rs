//! The stand-up and the ledger (roles.md section 4; ticket R20), through
//! the engine: two moved roles, `flywheel` the chair and `surveyor`.

use super::*;
use crate::store::{FigureOf, Outcome, Post};

pub(super) const OTHER: &str = "surveyor";

/// A harness where `flywheel` and `surveyor` both activate, with `extra`
/// added to surveyor's table.
pub(super) fn two(extra: &str) -> Harness {
    build(&format!(
        "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n{extra}"
    ))
}

/// Writes from here on are `id`'s, as a call under its token is; none
/// with `None`.
pub(super) fn acting(h: &mut Harness, id: Option<(i64, &str)>) {
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare).without_activation();
    h.store = match id {
        Some((id, role)) => store.with_activation(id, role),
        None => store,
    };
}

/// Each role has run once, so its `improve` run comes due.
pub(super) fn first_runs(h: &Harness) {
    for role in [ROLE, OTHER] {
        h.post("owner", role, PostKind::Post, None);
    }
    h.tick();
    h.tick();
}

/// The day turns: both `improve` runs start, held running. Returns them,
/// flywheel's first.
pub(super) fn improve_runs(h: &Harness) -> (i64, i64) {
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
pub(super) fn propose(h: &mut Harness, run: i64, role: &str, text: &str) -> i64 {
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
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: format!("Proposed LC-{change}."),
    };
    h.store.new_post(&report).unwrap();
    acting(h, None);
    change
}

pub(super) fn yard(h: &Harness, args: &[&str]) -> crate::cli::Output {
    let args = ["yard", "--config", "unused.toml"]
        .into_iter()
        .chain(args.iter().copied());
    let cli = crate::cli::Cli::try_parse_from(args).unwrap();
    crate::cli::execute_store(&cli.command, &h.store, &h.config, &mut std::io::empty()).unwrap()
}

/// A reply in topic `root` by `role`.
pub(super) fn reply(
    h: &Harness,
    role: &str,
    root: i64,
    body: &str,
) -> Result<i64, crate::store::StoreError> {
    let new = NewPost {
        sender: role.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: body.to_string(),
    };
    // An OBJECTION or WITHDRAWN line is the first line, so the post's
    // headline.
    h.store.new_post(&new).map(|post| post.id)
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
    h.post("owner", role, PostKind::Post, None);
    h.tick();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    h.jobs.hold(false);
    h.tick();
    brief
}

/// Both runs propose and report, then end; the stand-up opens. Returns
/// flywheel's change, surveyor's change and the root.
pub(super) fn opened(h: &mut Harness) -> (i64, i64, Post) {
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
fn standup_figure_reads_do_not_block_another_writer() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    let mut h = two("");
    let path = h._dir.join("standup-concurrent.db");
    h.store = Store::open(&path, h.clock.clone())
        .unwrap()
        .with_routing(h.config.park_routing());
    crate::store::testing::connection(&h.store)
        .execute_batch("CREATE TABLE concurrent_write (value INTEGER)")
        .unwrap();
    h.clock.advance(DAY);
    crate::store::testing::connection(&h.store).execute_batch(
        "INSERT INTO standups (started_at) VALUES (0);
         INSERT INTO ledger (standup, change, by, state, measure, role, value_then, events_then, measured_at, check_after, due_at, at)
         VALUES (1, 'previous change', 'flywheel', 'applied', 'activations', 'flywheel', 1.0, 1, 0, 1, 1, 0);
         INSERT INTO commitments (id, role, trigger, text, state, created_at, created_by, repeat, fires)
         VALUES (9001, 'flywheel', 'every:1h', 'review', 'open', 0, 'flywheel', 1, 3),
                (9002, 'flywheel', 'every:1h', 'review', 'fired', 0, 'flywheel', 1, 3);
         WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<3000)
         INSERT INTO posts (id, at, sender, addressee, kind, body)
         SELECT 100000+x, 1, 'yardd', 'flywheel', 'due',
                CASE WHEN x<=300 THEN 'Fire' || char(10) || char(10) || 'C-9001: review' ELSE 'unrelated' END FROM n;
         WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<300)
         INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at, cost_usd)
         SELECT 'flywheel', 'due', 'F-' || (100000+x), 'ended', 'settled', 1000, 1000, 86400000, 1.0 FROM n;
         INSERT INTO posts (id, at, sender, addressee, kind, body) VALUES
             (103001, 1, 'yardd', 'flywheel', 'due', 'Fire' || char(10) || char(10) || 'C-9002: review'),
             (103002, 1, 'yardd', 'flywheel', 'due', 'Fire' || char(10) || char(10) || 'C-9002: review'),
             (103003, 1, 'yardd', 'flywheel', 'due', 'Fire' || char(10) || char(10) || 'C-9002: review'),
             (103004, 1, 'yardd', 'flywheel', 'due', 'Fire' || char(10) || char(10) || 'C-9001: review');
         INSERT INTO role_batches (id, role, sweep_at, part) VALUES (1, 'flywheel', 0, 1);
         INSERT INTO role_batch_members (batch, kind, item, waiting_since, launched)
             VALUES (1, 'fire', 103001, 0, 1), (1, 'fire', 103002, 0, 1),
                    (1, 'fire', 103003, 0, 1), (1, 'fire', 103004, 0, 1);
         INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at, cost_usd)
             VALUES ('flywheel', 'due', 'S-1', 'ended', 'settled', 1000, 1000, 86400000, 1.0);"
    ).unwrap();

    let figures_start = std::time::Instant::now();
    assert!(
        h.store
            .test_standup_day_figures()
            .unwrap()
            .contains("flywheel")
    );
    eprintln!("day_figures on 300 runs: {:?}", figures_start.elapsed());
    let due = h.store.ledger(true, None).unwrap();
    assert_eq!(due.len(), 1);
    let due_start = std::time::Instant::now();
    assert!(h.store.due_line(&due[0]).unwrap().contains("now"));
    eprintln!("due_line on 300 runs: {:?}", due_start.elapsed());
    let result = Arc::new(Mutex::new(None));
    let observed = result.clone();
    let reading = Arc::new(AtomicBool::new(false));
    let armed = reading.clone();
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.busy_timeout(Duration::ZERO).unwrap();
    crate::store::testing::connection_mut(&mut h.store)
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "activations",
                    column_name: "pass_post"
                }
            ) {
                armed.store(true, Ordering::SeqCst);
            }
            Authorization::Allow
        }))
        .unwrap();
    crate::store::testing::connection_mut(&mut h.store)
        .progress_handler(
            1000,
            Some(move || {
                if reading.swap(false, Ordering::SeqCst) {
                    let mut observed = observed.lock().unwrap();
                    if observed.is_none() {
                        *observed = Some(
                            writer
                                .execute("INSERT INTO concurrent_write VALUES (1)", [])
                                .map(|_| ())
                                .map_err(|e| e.to_string()),
                        );
                    }
                }
                false
            }),
        )
        .unwrap();
    let started = std::time::Instant::now();
    h.store.standup_tick().unwrap();
    eprintln!(
        "stand-up tick on 3000 posts and 300 due runs: {:?}",
        started.elapsed()
    );
    let result = result.lock().unwrap();
    assert_eq!(result.as_ref().expect("figure read observed"), &Ok(()));
    drop(result);
    let root: i64 = crate::store::testing::connection(&h.store)
        .query_row(
            "SELECT topic FROM standups WHERE started_at = 0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let body = h.store.post(root).unwrap().body;
    assert!(
        body.contains("- commitment C-9001: 301 sessions, $300.50"),
        "{body}"
    );
    assert!(
        body.contains("- commitment C-9002: 1 sessions, $0.50"),
        "{body}"
    );
    assert!(body.contains("- C-9001 (flywheel)"), "{body}");
    assert!(body.contains("- C-9002 (flywheel)"), "{body}");
    crate::store::testing::execute(
        &h.store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled', ended_at = 86400000
         WHERE standup = 1 AND subject_kind = 'topic'",
        [],
    );
    h.tick();
    assert!(h.rows().iter().any(|row| row.role == ROLE
        && row.standup == Some(1)
        && row.subject == format!("topic:{root}")
        && row.state == ActivationState::Running));
}

#[test]
fn standup_reports_empty_sessions_for_both_roles_but_not_a_post() {
    let mut h = two("");
    first_runs(&h);
    let rows = h.rows();
    let fly = rows.iter().find(|a| a.role == ROLE).unwrap();
    let sur = rows.iter().find(|a| a.role == OTHER).unwrap();
    crate::store::testing::execute(
        &h.store,
        "UPDATE activations SET pass_post = CAST(subject_id AS INTEGER), cost_usd = 1.5 WHERE id = ?1",
        [fly.id],
    );
    crate::store::testing::execute(
        &h.store,
        "UPDATE activations SET cost_usd = 2.0 WHERE id = ?1",
        [sur.id],
    );
    crate::store::testing::execute(&h.store, "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at, cost_usd)
        SELECT role, subject_kind, subject_id, 'ended', 'settled', queued_at, started_at, ended_at, 8.0 FROM activations WHERE id = ?1", [fly.id]);
    crate::store::testing::execute(
        &h.store,
        "INSERT INTO writes (kind, ref, op, activation, at) SELECT 'post', 1, 'new', MAX(id), 0 FROM activations",
        [],
    );
    crate::store::testing::execute(
        &h.store,
        "INSERT INTO commitments (id, role, trigger, text, state, created_at, created_by, repeat, fires) VALUES (9001, 'flywheel', 'every:1h', 'review', 'open', 0, 'flywheel', 1, 3)",
        [],
    );
    crate::store::testing::execute(&h.store, "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at, cost_usd, cost_per_session, resumed, resumes)
        SELECT role, subject_kind, subject_id, 'ended', 'settled', queued_at, started_at, ended_at, 4.5, 1, 1, id FROM activations WHERE id = ?1", [fly.id]);
    for (kind, subject, cost) in [
        ("topic", "101", 10.0),
        ("topic", "102", 9.0),
        ("topic", "103", 8.0),
        ("topic", "104", 1.0),
        ("due", "9001", 20.0),
    ] {
        crate::store::testing::execute(&h.store, "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at, cost_usd)
            SELECT role, ?2, ?3, 'ended', 'settled', queued_at, started_at, ended_at, ?4 FROM activations WHERE id = ?1", rusqlite::params![fly.id, kind, subject, cost]);
    }
    crate::store::testing::execute(
        &h.store,
        "INSERT INTO commitments (id, role, trigger, text, state, created_at, created_by, repeat, fires) VALUES (9002, 'flywheel', 'every:1h', 'review', 'open', 0, 'flywheel', 1, 3)",
        [],
    );
    for age in [10_000_000_001_i64, 10_000_000_002, 10_000_000_003] {
        crate::store::testing::execute(&h.store, "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at)
            SELECT role, 'due', '9001', 'ended', 'settled', queued_at - ?2, started_at - ?2, ended_at - ?2 FROM activations WHERE id = ?1", rusqlite::params![fly.id, age]);
        crate::store::testing::execute(&h.store, "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason, queued_at, started_at, ended_at)
            SELECT role, 'due', '9002', 'ended', 'settled', queued_at - ?2, started_at - ?2, ended_at - ?2 FROM activations WHERE id = ?1", rusqlite::params![fly.id, age]);
        if age == 10_000_000_002 {
            crate::store::testing::execute(
                &h.store,
                "INSERT INTO writes (kind, ref, op, activation, at) SELECT 'post', 1, 'new', MAX(id), 0 FROM activations",
                [],
            );
        }
    }
    let (fly_run, sur_run) = improve_runs(&h);
    propose(&mut h, fly_run, ROLE, "chair's fact");
    propose(&mut h, sur_run, OTHER, "other's fact");
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let body = root(&h).body;
    assert!(body.contains("flywheel: 7 sessions, $52.50"), "{body}");
    assert!(body.contains("surveyor: 1 sessions, $2.00"), "{body}");
    let top = body
        .split("Top starters by cost:\n")
        .nth(1)
        .unwrap()
        .split("Commitments with")
        .next()
        .unwrap();
    assert_eq!(
        top.lines().collect::<Vec<_>>(),
        vec![
            "- commitment C-9001: 1 sessions, $20.00",
            "- thread P-101: 1 sessions, $10.00",
            "- thread P-102: 1 sessions, $9.00",
            "- thread P-103: 1 sessions, $8.00",
            "- posting role owner: 3 sessions, $6.50",
        ]
    );
    assert!(body.contains("- C-9001 (flywheel)"), "{body}");
    assert!(!body.contains("- C-9002 (flywheel)"), "{body}");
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
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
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
        .filter(|brief| brief.starts_with("<yard-fixed>\n## How a self-improvement run works"))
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
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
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
    assert!(h.store.resolve_topic(root.id, OTHER, None).is_err());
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
    h.store.resolve_topic(first.id, ROLE, None).unwrap();
    assert_eq!(h.store.lesson_change(late).unwrap().state, "proposed");
    // Its run ends; the next stand-up carries its change.
    h.jobs.hold(false);
    h.tick();
    h.clock.advance(DAY);
    // Both new runs end before the open: nobody is missing from it.
    h.tick();
    h.tick();
    h.tick();
    h.tick();
    let second: Post = h
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "all",
            after: first.id,
            kind: Some(PostKind::Post),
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
    h.post("owner", ROLE, PostKind::Post, None);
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
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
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
            kind: Some(PostKind::Post),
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

/// `sender`'s `post` of `body` in topic `root` with `--to` each of `to`,
/// through the CLI, where a reply's `--to` is a tag. Returns the post.
pub(super) fn say(
    h: &Harness,
    sender: &str,
    to: &[&str],
    root: i64,
    body: &str,
) -> Result<i64, String> {
    let root = root.to_string();
    let mut args = vec!["yard", "--config", "unused.toml", "post", "--from", sender];
    for name in to {
        args.extend(["--to", name]);
    }
    args.extend(["--kind", "post", "--reply-to", &root, "--text", body]);
    let cli = crate::cli::Cli::try_parse_from(args).unwrap();
    let output =
        crate::cli::execute_store(&cli.command, &h.store, &h.config, &mut std::io::empty())
            .map_err(|error| error.to_string())?;
    assert_eq!(output.code, 0, "{}", output.text);
    Ok(output.text.lines().next().unwrap().parse().unwrap())
}

/// D-1503-1: the chair's first reply to `owner` is the summary, taken at
/// 1,500 bytes and refused past it; a later one has no such limit.
fn check_the_chairs_summary(h: &Harness, chair: &str, root: i64) {
    let standup = h.store.standup_of_topic(root).unwrap().unwrap();
    let refused = say(h, chair, &["owner"], root, &"x".repeat(1501)).unwrap_err();
    assert!(
        refused.contains("at most 1500 bytes; this one is 1501"),
        "{refused}"
    );
    assert_eq!(h.store.summary_of(standup).unwrap(), None);
    let summary = say(h, chair, &["owner"], root, &"x".repeat(1500)).unwrap();
    assert_eq!(h.store.summary_of(standup).unwrap(), Some(summary));
    say(h, chair, &["owner"], root, &"y".repeat(4000)).unwrap();
    assert_eq!(h.store.summary_of(standup).unwrap(), Some(summary));
}

#[test]
fn an_activation_chairs_first_reply_to_owner_is_the_summary_of_at_most_1500_bytes() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    // Another role's reply to the owner is no summary.
    say(&h, OTHER, &["owner"], root.id, &"z".repeat(1600)).unwrap();
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let chair = turn(&h, ROLE, root.id);
    acting(&mut h, Some((chair.id, ROLE)));
    check_the_chairs_summary(&h, ROLE, root.id);
    acting(&mut h, None);
}

/// The ordinary runs, no stand-up turns, of topic `root`: each one's role.
fn owner_runs(h: &Harness, root: i64) -> Vec<String> {
    let subject = format!("topic:{root}");
    let mut roles: Vec<String> = h
        .rows()
        .into_iter()
        .filter(|row| row.subject == subject && row.standup.is_none())
        .map(|row| row.role)
        .collect();
    roles.sort();
    roles
}

/// D-1511-1, before the close: the owner's post starts an ordinary run of
/// the chair, or of the role it tags or replies to, which counts for
/// nothing in the stand-up.
#[test]
fn an_owner_post_in_an_open_standup_starts_an_ordinary_run_that_counts_for_nothing() {
    let mut h = two("");
    let (_, theirs, root) = opened(&mut h);
    let standup = h.store.standup_of_topic(root.id).unwrap().unwrap();
    // A role's post starts none.
    let note = reply(&h, OTHER, root.id, "Nothing to add.").unwrap();
    assert!(owner_runs(&h, root.id).is_empty());
    say(&h, "owner", &[], root.id, "What does this mean?").unwrap();
    assert_eq!(owner_runs(&h, root.id), [ROLE]);
    // A reply that quotes a role's post starts that role, not the chair.
    let quoting = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(note),
        body: "Why nothing?".to_string(),
    };
    h.store
        .with_quote(Some(note), || h.store.new_post(&quoting))
        .unwrap();
    assert_eq!(owner_runs(&h, root.id), [ROLE, OTHER]);
    // The chair's ordinary run starts, and writes what would count from
    // its stand-up turn.
    h.tick();
    let subject = format!("topic:{}", root.id);
    let run = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.subject == subject && row.standup.is_none())
        .unwrap();
    assert_eq!(run.state, ActivationState::Running);
    acting(&mut h, Some((run.id, ROLE)));
    reply(&h, ROLE, root.id, &format!("OBJECTION LC-{theirs}\nNo.")).unwrap();
    say(&h, ROLE, &["owner"], root.id, &"x".repeat(1600)).unwrap();
    acting(&mut h, None);
    assert_eq!(h.store.summary_of(standup).unwrap(), None);
    // The chair's turn still comes, beside its ordinary run.
    h.jobs.hold(false);
    for _ in 0..4 {
        h.tick();
    }
    assert!(h.rows().iter().any(|row| row.role == ROLE
        && row.subject == subject
        && row.standup.is_some()
        && row.state != ActivationState::Queued));
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    assert_eq!(h.store.lesson_change(theirs).unwrap().state, "applied");
}

/// D-1511-1: a run the owner's post started, still running when the chair's
/// turn comes due, does not hold it, whether the other role's turn ended or
/// `standup_wait_minutes` passed, and at `max_parallel = 1`.
#[test]
fn a_running_owner_reply_does_not_hold_the_chairs_turn() {
    for (parallel, other_ends) in [(2, true), (1, true), (2, false), (1, false)] {
        let case = format!("max_parallel {parallel}, the other ends: {other_ends}");
        let mut h = build(&format!(
            "max_tokens_per_day = 100000000\nmax_parallel = {parallel}\n\n\
             [roles.{OTHER}]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n"
        ));
        let (_, _, root) = opened(&mut h);
        h.clock.advance(Duration::from_secs(20 * 60));
        say(&h, "owner", &[], root.id, "What does this mean?").unwrap();
        h.tick();
        let subject = format!("topic:{}", root.id);
        let chairs = |h: &Harness, turn: bool| -> Vec<Activation> {
            h.rows()
                .into_iter()
                .filter(|row| {
                    row.role == ROLE && row.subject == subject && row.standup.is_some() == turn
                })
                .collect()
        };
        let [run] = chairs(&h, false).try_into().unwrap();
        assert_eq!(run.state, ActivationState::Running, "{case}");
        assert!(chairs(&h, true).is_empty(), "{case}");
        // Every job is still held: only the chair's turn comes due.
        match other_ends {
            true => {
                h.store
                    .stop_activation(turn(&h, OTHER, root.id).id)
                    .unwrap();
            }
            false => h.clock.advance(Duration::from_secs(10 * 60)),
        }
        h.tick();
        h.tick();
        let [chair] = chairs(&h, true).try_into().unwrap();
        assert_eq!(chair.state, ActivationState::Running, "{case}");
        assert_eq!(h.row(run.id).state, ActivationState::Running, "{case}");
        // Two conversations at once, so two sessions.
        assert_ne!(chair.session_id, run.session_id, "{case}");
        // A second post to the chair waits for the run it has.
        say(&h, "owner", &[], root.id, "And this?").unwrap();
        h.tick();
        assert_eq!(chairs(&h, false).len(), 1, "{case}");
    }
}

/// D-1503-1 point 3: a reply to one of the owner's posts is to the owner,
/// tagged or not, so the chair's first one is the summary.
fn check_an_untagged_summary(h: &Harness, chair: &str, root: i64, asked: i64) {
    let standup = h.store.standup_of_topic(root).unwrap().unwrap();
    // Its reply to another's post is not to the owner.
    say(h, chair, &[], root, &"w".repeat(1600)).unwrap();
    assert_eq!(h.store.summary_of(standup).unwrap(), None);
    let refused = say(h, chair, &[], asked, &"x".repeat(1501)).unwrap_err();
    assert!(
        refused.contains("at most 1500 bytes; this one is 1501"),
        "{refused}"
    );
    let summary = say(h, chair, &[], asked, &"x".repeat(1500)).unwrap();
    assert_eq!(h.store.summary_of(standup).unwrap(), Some(summary));
    say(h, chair, &["owner"], root, &"y".repeat(4000)).unwrap();
    assert_eq!(h.store.summary_of(standup).unwrap(), Some(summary));
}

#[test]
fn an_activation_chairs_untagged_reply_to_the_owners_post_is_the_summary() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let asked = say(&h, "owner", &[OTHER], root.id, "What does this mean?").unwrap();
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let chair = turn(&h, ROLE, root.id);
    assert!(chair.standup.is_some());
    acting(&mut h, Some((chair.id, ROLE)));
    check_an_untagged_summary(&h, ROLE, root.id, asked);
    acting(&mut h, None);
}

#[test]
fn a_session_chairs_untagged_reply_to_the_owners_post_is_the_summary() {
    const CHIEF: &str = "chief";
    let mut h = build_chaired(
        &format!(
            "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\n"
        ),
        CHIEF,
    );
    let (_, _, root) = opened(&mut h);
    let asked = say(&h, "owner", &[], root.id, "What does this mean?").unwrap();
    check_an_untagged_summary(&h, CHIEF, root.id, asked);
}

/// D-1511-1, after the close: the owner's post still starts the chair, or
/// the role it tags.
#[test]
fn an_owner_post_in_a_closed_standup_starts_the_chair_or_the_tagged_role() {
    for (to, started) in [(&[][..], ROLE), (&[OTHER][..], OTHER)] {
        let mut h = two("");
        let (_, _, root) = opened(&mut h);
        h.store.resolve_topic(root.id, ROLE, None).unwrap();
        reply(&h, OTHER, root.id, "A late note.").unwrap();
        assert!(owner_runs(&h, root.id).is_empty());
        say(&h, "owner", to, root.id, "And now?").unwrap();
        assert_eq!(owner_runs(&h, root.id), [started]);
    }
}

/// D-1464-1: `--fyi` wins over the start the owner's post in a stand-up
/// makes, and no brief lists the post: a stand-up's posts never are.
#[test]
fn an_owner_post_in_a_standup_neither_starts_nor_is_listed_to_the_role_its_fyi_names() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root.id),
        body: "Only so you know.".to_string(),
    };
    let fyi = [ROLE.to_string()];
    h.store
        .write_post_fyi(&new, &[], &fyi, (None, None), None, None, &[])
        .unwrap();
    assert!(owner_runs(&h, root.id).is_empty());
    let read_at = h.store.write_seq().unwrap();
    assert!(h.store.unshown_fyi(ROLE, read_at).unwrap().is_empty());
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
        "post",
        "--reply-to",
        &id,
        "--text",
        "x",
    ];
    assert_eq!(refused(OTHER, &reply), None);
    assert_eq!(refused(OTHER, &["read", "--topic", &id]), None);
    // A thread as Markdown is a read, as `read --topic` is.
    assert_eq!(refused(OTHER, &["export", "--topic", &id]), None);
    for args in [
        &["unpark", "t-1", "--by", OTHER, "--note", "go"][..],
        &["ledger", "measure", "LE-1", "--figure", "activations"],
        &["resolve", &id, "--by", OTHER],
        &[
            "post", "--from", OTHER, "--to", "owner", "--kind", "post", "--text", "x",
        ],
        &["lesson", "retire", "1", "--why", "x", "--evidence", "A-1"],
    ] {
        assert!(refused(OTHER, args).is_some(), "{args:?}");
    }
    // The chair's token also takes the ledger and the close; its summary
    // is a reply, so it starts no thread of its own.
    for args in [
        &["ledger", "measure", "LE-1", "--figure", "activations"][..],
        &["resolve", &id, "--by", ROLE],
        &[
            "post",
            "--from",
            ROLE,
            "--to",
            "owner",
            "--kind",
            "post",
            "--reply-to",
            &id,
            "--text",
            "x",
        ],
    ] {
        assert_eq!(refused(ROLE, args), None, "{args:?}");
    }
    let top = [
        "post", "--from", ROLE, "--to", "owner", "--kind", "post", "--text", "x",
    ];
    assert!(refused(ROLE, &top).is_some());
    assert!(refused(ROLE, &["unpark", "t-1", "--by", ROLE, "--note", "go"]).is_some());
    // Both compaction hooks run under the token, for a participant and the
    // chair alike.
    for role in [OTHER, ROLE] {
        for args in [
            &["activation", "compact-note"][..],
            &["activation", "restore"],
            &["activation", "restored", "--shown-seq", "3"],
        ] {
            assert_eq!(refused(role, args), None, "{role} {args:?}");
        }
    }
    // A reply elsewhere is refused.
    let other = h.post("owner", ROLE, PostKind::Post, None).to_string();
    let elsewhere = [
        "post",
        "--from",
        OTHER,
        "--kind",
        "post",
        "--reply-to",
        &other,
        "--text",
        "x",
    ];
    assert!(refused(OTHER, &elsewhere).is_some());
}

/// A chair with `activations = false` is a session (t-1201): config load
/// takes it beside two moved roles, both moved roles take a turn, and when
/// they have ended yardd asks the chair in the topic, which reaches its
/// inbox; no activation of the chair starts. Left open
/// `standup_wait_minutes` after it was asked, it raises one alert to the
/// chair, not the owner. The chair's resolve under its own name closes the
/// stand-up and the alert.
#[test]
fn a_session_chair_is_asked_in_the_topic_and_closes_it_with_no_activation() {
    const CHIEF: &str = "chief";
    let mut h = build_chaired(
        &format!(
            "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\n"
        ),
        CHIEF,
    );
    assert_eq!(h.store.standup_chair(), CHIEF);
    let (mine, theirs, root) = opened(&mut h);
    assert!(
        root.body.contains(&format!("{CHIEF} chairs it")),
        "{}",
        root.body
    );
    // Each moved role takes a turn: neither is the chair.
    let turns = |h: &Harness| -> Vec<Activation> {
        h.rows()
            .into_iter()
            .filter(|row| row.subject == format!("topic:{}", root.id))
            .collect()
    };
    let mut roles: Vec<String> = turns(&h).into_iter().map(|row| row.role).collect();
    roles.sort();
    assert_eq!(roles, [ROLE, OTHER]);
    let inbox = |h: &Harness| -> Vec<Post> {
        let filter = PostFilter {
            addressee: CHIEF,
            after: root.id,
            kind: None,
            open_questions: false,
        };
        h.store.read_posts(&filter).unwrap()
    };
    // Nothing is asked of the chair while the others run.
    assert!(inbox(&h).is_empty());
    h.jobs.hold(false);
    h.tick();
    h.tick();
    // They have ended: yardd asks the chair in the topic.
    let asked = inbox(&h);
    let [ask] = asked.as_slice() else {
        panic!("one post to the chair: {asked:?}")
    };
    assert_eq!((ask.sender.as_str(), ask.topic), ("yardd", Some(root.id)));
    assert!(ask.body.contains("your turn as chair"), "{}", ask.body);
    assert!(
        ask.body
            .contains(&format!("yard resolve P-{} --by {CHIEF}", root.id)),
        "{}",
        ask.body
    );
    h.tick();
    assert_eq!(turns(&h).len(), 2);
    assert!(h.rows().iter().all(|row| row.role != CHIEF));
    check_the_chairs_summary(&h, CHIEF, root.id);
    // Left open `standup_wait_minutes` more, it raises one alert to the
    // chair, and none to the owner.
    let alerts_to_chief = |h: &Harness| -> Vec<Post> {
        let filter = PostFilter {
            addressee: CHIEF,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        h.store.read_posts(&filter).unwrap()
    };
    assert!(alerts_to_chief(&h).is_empty());
    h.clock.advance(Duration::from_secs(30 * 60));
    h.tick();
    h.clock.advance(Duration::from_secs(30 * 60));
    h.tick();
    let alerts = alerts_to_chief(&h);
    let [alert] = alerts.as_slice() else {
        panic!("one alert to the chair: {alerts:?}")
    };
    assert!(alert.body.contains("is not closed"), "{}", alert.body);
    // The owner's alerts here are the held runs' timeouts, none the
    // stand-up's.
    let owners = h.alerts();
    assert!(!owners.iter().any(|a| a.contains("Stand-up")), "{owners:?}");
    assert!(h.store.topic(alert.id).unwrap().open);
    assert!(h.rows().iter().all(|row| row.role != CHIEF));
    // The chair's session does step 5 through the CLI: a measure, then
    // the resolve, which closes the alert too.
    let entry = h
        .store
        .ledger(false, None)
        .unwrap()
        .into_iter()
        .find(|entry| entry.change.starts_with(&format!("LC-{mine}")))
        .unwrap();
    yard(
        &h,
        &[
            "ledger",
            "measure",
            &format!("{}", entry.id),
            "--figure",
            "activations",
            "--by",
            CHIEF,
        ],
    );
    assert_eq!(
        h.store.ledger_entry(entry.id).unwrap().measure.as_deref(),
        Some("activations")
    );
    yard(&h, &["resolve", &root.id.to_string(), "--by", CHIEF]);
    assert_eq!(h.store.lesson_change(mine).unwrap().state, "applied");
    assert_eq!(h.store.lesson_change(theirs).unwrap().state, "applied");
    assert!(!h.store.topic(alert.id).unwrap().open);
    assert!(h.rows().iter().all(|row| row.role != CHIEF));
}

/// t-1455: the close command yardd's post gives the chair runs as written.
#[test]
fn the_close_command_the_chairs_post_gives_runs() {
    const CHIEF: &str = "chief";
    let mut h = build_chaired(
        &format!(
            "max_tokens_per_day = 100000000\n\n[roles.{OTHER}]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\n"
        ),
        CHIEF,
    );
    let (_, _, root) = opened(&mut h);
    h.jobs.hold(false);
    h.tick();
    h.tick();
    let filter = PostFilter {
        addressee: CHIEF,
        after: root.id,
        kind: None,
        open_questions: false,
    };
    let asked = h.store.read_posts(&filter).unwrap();
    let command = asked[0]
        .body
        .split('`')
        .find(|part| part.starts_with("yard resolve "))
        .unwrap();
    let args: Vec<&str> = command.split(' ').skip(1).collect();
    yard(&h, &args);
    assert!(!h.store.topic(root.id).unwrap().open, "{command}");
}

/// A change to a figure's wording: the day's figure window covers the UTC
/// day it ends in.
#[test]
fn long_sessions_counts_the_day_the_window_ends_in() {
    let h = two("");
    let day = h.store.last_days(1).unwrap().remove(0);
    h.store
        .record_session_day(&crate::store::SessionDay {
            role: ROLE.to_string(),
            day,
            tokens_in: 1,
            cache_read: 1,
            cache_write: 1,
            tokens_out: 1,
            wall_ms: 1,
            turns: 1,
            recorded_by: ROLE.to_string(),
            recorded_at: crate::types::Timestamp(0),
            cost_usd: None,
        })
        .unwrap();
    let of = FigureOf {
        role: Some(ROLE.to_string()),
        ..FigureOf::default()
    };
    let now = h.store.now().0;
    let day_ms = DAY.as_millis() as i64;
    let measured = h
        .store
        .figure("long_sessions", &of, now - day_ms, now)
        .unwrap();
    assert_eq!(measured.value, Some(1.0));
}

#[test]
fn an_outcome_that_did_not_help_is_put_to_the_role_that_made_the_change() {
    let mut h = two("");
    let (mine, theirs, root) = opened(&mut h);
    let entry = h
        .store
        .ledger(false, None)
        .unwrap()
        .into_iter()
        .find(|entry| entry.lesson_change == Some(theirs))
        .unwrap()
        .id;
    let of = FigureOf::default();
    h.store
        .ledger_measure(entry, ROLE, "activations", &of, Some(1))
        .unwrap();
    let _ = mine;
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    h.clock.advance(DAY);
    h.store
        .ledger_outcome(entry, ROLE, Outcome::NoChange, "no fewer misses")
        .unwrap();
    let put: Vec<Post> = h
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: OTHER,
            after: root.id,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.body.contains(&format!("LE-{entry} ")))
        .collect();
    assert_eq!(put.len(), 1, "{put:?}");
    assert!(
        put[0].body.contains("Reverse it, or keep it"),
        "{}",
        put[0].body
    );
}

/// A run that failed and restarted is a missing role: its proposal from the
/// ended attempt waits for the next stand-up.
#[test]
fn a_proposal_of_a_run_that_restarted_and_still_runs_is_held_for_the_next_standup() {
    let mut h = two("");
    first_runs(&h);
    for _ in 0..2 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    let (fly, sur) = improve_runs(&h);
    let late = propose(&mut h, fly, ROLE, "restarted lesson");
    propose(&mut h, sur, OTHER, "other lesson");
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    assert_eq!(h.row(fly).state, ActivationState::Ended);
    let restart = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.subject == "improve" && row.id != fly)
        .unwrap();
    assert_ne!(restart.state, ActivationState::Ended);
    h.clock.advance(Duration::from_secs(61 * 60));
    h.tick();
    let first = root(&h);
    assert!(
        first.body.contains(&format!("Missing: {ROLE}")),
        "{}",
        first.body
    );
    assert!(
        !first.body.contains(&format!("LC-{late}")),
        "{}",
        first.body
    );
    assert_eq!(h.store.lesson_change(late).unwrap().standup, None);
}

/// A ticket an `improve` run files after the previous stand-up opened is in
/// the next one's ledger, though the run started before that open; and a
/// charter edit is listed once applied, not when ratified.
#[test]
fn a_late_ticket_and_an_applied_charter_edit_are_in_the_next_standups_ledger() {
    let mut h = two("");
    first_runs(&h);
    let (fly, sur) = improve_runs(&h);
    propose(&mut h, sur, OTHER, "on time");
    h.store.stop_activation(sur).unwrap();
    h.tick();
    h.clock.advance(Duration::from_secs(61 * 60));
    h.tick();
    let first = root(&h);
    // Flywheel's run still runs; it files a ticket after the open.
    acting(&mut h, Some((fly, ROLE)));
    crate::store::testing::ticket(&h.store, "filed late", &[]);
    acting(&mut h, None);
    let decision = h.post(ROLE, OTHER, PostKind::Post, None);
    // The diff is ratified at once, but only an apply is an edit: the record
    // `yard role charter apply` writes.
    h.store
        .record_charter_changed(OTHER, ROLE, decision, 3, "old")
        .unwrap();
    h.store.resolve_topic(first.id, ROLE, None).unwrap();
    h.jobs.hold(false);
    h.tick();
    h.clock.advance(DAY);
    h.tick();
    h.clock.advance(Duration::from_secs(61 * 60));
    h.tick();
    let changes: Vec<String> = h
        .store
        .ledger(false, None)
        .unwrap()
        .into_iter()
        .map(|entry| entry.change)
        .collect();
    assert!(
        changes.iter().any(|c| c.contains("ticket \"filed late\"")),
        "{changes:?}"
    );
    let edits = changes
        .iter()
        .filter(|c| c.contains("charter edit"))
        .count();
    assert_eq!(edits, 1, "{changes:?}");
}

/// Roles whose runs fall due on different ticks read together: a run queued
/// while another's round waits to open joins it.
#[test]
fn improve_runs_queued_on_different_ticks_join_one_standup() {
    let h = build(&format!(
        "max_tokens_per_day = 100000000\nimprove_every_hours = 6\n\n[roles.{OTHER}]\n\
         charter = {{CHARTER}}\nmodel = {{ model = \"model-a\", effort = \"medium\", \
         family = \"family-a\" }}\nmax_tokens_per_day = 100000000\nimprove_every_hours = 4\n"
    ));
    first_runs(&h);
    h.jobs.hold(true);
    h.clock.advance(Duration::from_secs(4 * 60 * 60));
    h.tick();
    h.clock.advance(Duration::from_secs(2 * 60 * 60));
    h.tick();
    let runs: Vec<Activation> = h
        .rows()
        .into_iter()
        .filter(|row| row.subject == "improve" && row.retry_of.is_none())
        .collect();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs[0].standup.is_some() && runs[0].standup == runs[1].standup);
}

/// A bad `--seen` on a resolved stand-up is the usage error, as on any
/// thread (D-364-1, 4); a good one is taken, since a settled thread still
/// takes posts.
#[test]
fn a_bad_seen_on_a_resolved_standup_is_a_usage_error_and_a_good_one_is_taken() {
    use crate::store::StoreError;
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    h.store.resolve_topic(root.id, ROLE, None).unwrap();
    let send = |seen: i64| {
        let new = NewPost {
            sender: OTHER.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root.id),
            body: "late".to_string(),
        };
        h.store
            .write_post_seen(&new, &[], (None, None), None, Some(seen), &[])
    };
    assert!(matches!(send(999_999), Err(StoreError::BadSeen(_))));
    assert!(send(root.id).is_ok());
}

/// F-1804, F-1813: after a compaction a stand-up activation's brief still
/// ends on the stand-up's text and its own ask, the chair's or a
/// participant's, with only part 6 replaced.
#[test]
fn a_restore_in_a_standup_activation_keeps_the_standups_text_and_ask() {
    let mut h = two("");
    let (_, _, root) = opened(&mut h);
    let standup_text =
        std::fs::read_to_string(h.config.jobs.briefs.join(crate::standup::BRIEF_FILE)).unwrap();
    let subject = format!("topic:{}", root.id);
    let check = |h: &Harness, role: &str, ask: &str| {
        let row = h
            .rows()
            .into_iter()
            .find(|row| row.role == role && row.subject == subject)
            .unwrap();
        let (text, ..) = restore(&h.store, &h.config, row.id).unwrap();
        assert!(text.contains(standup_text.trim_end()), "{role}: {text}");
        assert!(text.contains(ask), "{role}: {text}");
        // Equal to the start's brief from the stand-up's heading on.
        let started = h
            .jobs
            .started()
            .into_iter()
            .map(|spec| spec.brief)
            .find(|brief| brief.contains(ask))
            .unwrap();
        let tail = |text: &str| text[text.find("## The stand-up").unwrap()..].to_string();
        assert_eq!(tail(&text), tail(&started), "{role}");
    };
    check(&h, OTHER, "Read stand-up");
    // The participant ends; the chair's runs.
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    check(&h, ROLE, "You chair stand-up");
}

/// Both runs propose, report and end settled; `after` later the stand-up
/// opens and surveyor's turn starts. Returns surveyor's run and the root.
fn opened_after(h: &mut Harness, after: Duration) -> (i64, Post) {
    opened_late(h, Duration::ZERO, after)
}

/// As `opened_after`, but surveyor's run was last run by its harness `lag`
/// before `yardd` read its end, as after a restart.
fn opened_late(h: &mut Harness, lag: Duration, after: Duration) -> (i64, Post) {
    let sur = improve_settled(h, lag);
    (sur, opens(h, after))
}

/// Both runs propose, report and end settled, surveyor's last run by its
/// harness `lag` before `yardd` read its end. Returns surveyor's run.
pub(super) fn improve_settled(h: &mut Harness, lag: Duration) -> i64 {
    first_runs(h);
    // The first runs end unsettled; they are not resumed here.
    h.jobs.resumable();
    let (fly, sur) = improve_runs(h);
    propose(h, fly, ROLE, "beta: the chair's lesson");
    propose(h, sur, OTHER, "alpha: surveyor's lesson");
    let handle = h.row(sur).handle.unwrap();
    let finished = crate::types::Timestamp(h.store.now().0 - lag.as_millis() as i64);
    h.jobs.finish_at(&handle, finished);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(sur).end_reason, Some(EndReason::Settled));
    sur
}

/// `after` later the stand-up opens and surveyor's turn starts. Returns the
/// root.
pub(super) fn opens(h: &Harness, after: Duration) -> Post {
    h.clock.advance(after);
    h.jobs.hold(true);
    h.tick();
    root(h)
}

/// The stand-up turn of `role` in topic `root`.
pub(super) fn turn(h: &Harness, role: &str, root: i64) -> Activation {
    h.rows()
        .into_iter()
        .find(|row| row.role == role && row.subject == format!("topic:{root}"))
        .unwrap()
}

/// D-1076-1: a stand-up turn 10 minutes after its role's improve run ended
/// settled resumes that run's conversation with one message: the topic's
/// posts, the stand-up's rules and the ask, and none of the activation
/// brief's inputs. The topic session adopts the conversation as its job.
#[test]
fn a_standup_turn_within_the_cache_ttl_resumes_the_improve_run_with_only_the_topic() {
    let mut h = two("");
    let (sur, root) = opened_after(&mut h, Duration::from_secs(10 * 60));
    let row = turn(&h, OTHER, root.id);
    let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert_eq!(Some(from.0), h.row(sur).handle);
    assert_eq!((row.resumes, row.resumed), (Some(sur), true));
    let standup_text =
        std::fs::read_to_string(h.config.jobs.briefs.join(crate::standup::BRIEF_FILE)).unwrap();
    for needed in [
        format!("### P-{}", root.id),
        "## The stand-up".to_string(),
        standup_text.trim_end().to_string(),
        "Read stand-up SU-".to_string(),
    ] {
        assert!(prompt.contains(&needed), "{needed}\n{prompt}");
    }
    for input in [
        "<yard-fixed>",
        "## How an activation works",
        "## Charter",
        "## The factory now",
        "## The ask",
        &format!("## {}", crate::brief::HEADLINES),
    ] {
        assert!(!prompt.contains(input), "{input}\n{prompt}");
    }
    let session = h.store.role_session(row.session_id.unwrap()).unwrap();
    assert_eq!(session.kind, "topic");
    assert_eq!(session.job, row.handle);
    // A later turn on the topic resumes the adopted conversation, and
    // sends the activation's fixed part, which that conversation never had
    // (it holds the improve run's).
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    h.jobs.hold(true);
    reply(&h, ROLE, root.id, "OBJECTION LC-2\nIt is wrong.").unwrap();
    h.tick();
    let again = h.store.role_session(row.session_id.unwrap()).unwrap();
    let [_, (from, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert_eq!(Some(from.0), row.handle);
    assert!(
        prompt.contains("The fixed part of your brief changed"),
        "{prompt}"
    );
    assert!(prompt.contains("<yard-fixed>"), "{prompt}");
    assert_ne!(again.job, row.handle);
    assert_ne!(again.fixed_hash, h.row(sur).stable_hash);
}

/// `yard session reset` on the topic session asks for a new conversation
/// from a full brief: the next turn does not adopt the improve run again.
#[test]
fn a_reset_standup_session_does_not_adopt_the_improve_run_again() {
    let mut h = two("");
    let (_, root) = opened_after(&mut h, Duration::from_secs(10 * 60));
    let row = turn(&h, OTHER, root.id);
    h.jobs.hold(false);
    h.tick();
    h.store
        .reset_session(row.session_id.unwrap(), OTHER, "start over")
        .unwrap();
    h.jobs.hold(true);
    reply(&h, ROLE, root.id, "OBJECTION LC-2\nIt is wrong.").unwrap();
    h.tick();
    // Only the first turn went on from a conversation.
    assert_eq!(h.jobs.resumed().len(), 1);
    let last = h
        .rows()
        .into_iter()
        .rfind(|row| row.role == OTHER && row.subject == format!("topic:{}", root.id))
        .unwrap();
    assert_ne!(last.id, row.id);
    assert!(!last.resumed, "{last:?}");
}

/// An unrestored compaction in the adopted conversation ends the turn
/// `compacted` and asks for a fresh start (roles.md section 10): the retry,
/// still inside the improve run's cache TTL, does not adopt it again.
#[test]
fn a_compacted_adopted_standup_turn_restarts_fresh_not_from_the_improve_run() {
    let mut h = two("");
    let (_, root) = opened_after(&mut h, Duration::from_secs(10 * 60));
    let row = turn(&h, OTHER, root.id);
    assert!(row.resumed, "{row:?}");
    // The adopted conversation compacts, and no restore ran for it.
    h.jobs.use_compactions_confirmed(Some(1));
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Compacted));
    let session = h.store.role_session(row.session_id.unwrap()).unwrap();
    assert!(session.reset_at.is_some(), "{session:?}");
    // The retry started in the same tick; its job is not the adopted one.
    assert_ne!(session.job, row.handle);
    let retry = h
        .rows()
        .into_iter()
        .find(|next| next.retry_of == Some(row.id))
        .unwrap();
    // Only the first turn went on from a conversation.
    assert_eq!(h.jobs.resumed().len(), 1);
    assert!(!retry.resumed, "{retry:?}");
}

/// Past the harness's cache TTL (the test models are served by claude,
/// an hour) the stand-up turn starts fresh from the full brief, as before.
#[test]
fn a_standup_turn_past_the_cache_ttl_starts_fresh() {
    let mut h = two("");
    let (_, root) = opened_after(&mut h, Duration::from_secs(70 * 60));
    let row = turn(&h, OTHER, root.id);
    assert!(h.jobs.resumed().is_empty());
    assert_eq!((row.resumes, row.resumed), (None, false));
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(brief.contains("## Charter"), "{brief}");
    assert!(brief.contains("## The stand-up"), "{brief}");
}

/// The cache TTL is the harness's: a claude session is warm for an hour, so
/// 40 minutes after the improve run it resumes; a Fiber one for
/// half an hour, so it starts fresh.
#[test]
fn a_standup_turn_40_minutes_after_resumes_on_claude_and_starts_fresh_elsewhere() {
    for (harness, resumes) in [("claude", true), ("fiber", false)] {
        let mut h = two("");
        for (name, entry) in h.config.harness.iter_mut() {
            entry.models.retain(|model| model != "model-a");
            if name == harness {
                entry.models.push("model-a".to_string());
            }
        }
        let (_, root) = opened_after(&mut h, Duration::from_secs(40 * 60));
        let row = turn(&h, OTHER, root.id);
        assert_eq!(row.resumed, resumes, "{harness}");
        assert_eq!(h.jobs.resumed().len(), usize::from(resumes), "{harness}");
    }
}

/// A model no harness serves is taken at the shorter TTL.
#[test]
fn the_cache_ttl_of_a_model_no_harness_serves_is_five_minutes() {
    let mut h = two("");
    let hour = Duration::from_secs(60 * 60);
    assert_eq!(cache_ttl(&h.config, "model-a"), hour);
    for entry in h.config.harness.values_mut() {
        entry.models.retain(|model| model != "model-a");
    }
    assert_eq!(cache_ttl(&h.config, "model-a"), Duration::from_secs(5 * 60));
    let (_, root) = opened_after(&mut h, Duration::from_secs(40 * 60));
    assert!(!turn(&h, OTHER, root.id).resumed);
}

/// The TTL runs from the harness's last turn, not from when `yardd` read
/// the job's end: a run that finished 70 minutes before `yardd` collected
/// it is cold though collected a minute ago.
#[test]
fn a_standup_turn_after_a_late_collected_improve_run_starts_fresh() {
    let mut h = two("");
    let (_, root) = opened_late(
        &mut h,
        Duration::from_secs(70 * 60),
        Duration::from_secs(60),
    );
    let row = turn(&h, OTHER, root.id);
    assert!(h.jobs.resumed().is_empty());
    assert_eq!((row.resumes, row.resumed), (None, false));
}

/// A run whose harness last turn is unknown is not warm.
#[test]
fn a_standup_turn_after_an_improve_run_with_no_finish_time_starts_fresh() {
    let mut h = two("");
    first_runs(&h);
    h.jobs.resumable();
    let (fly, sur) = improve_runs(&h);
    propose(&mut h, fly, ROLE, "beta: the chair's lesson");
    propose(&mut h, sur, OTHER, "alpha: surveyor's lesson");
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let row = turn(&h, OTHER, root(&h).id);
    assert!(!row.resumed && h.jobs.resumed().is_empty());
}

/// A harness that is no longer the one the improve run ran in cannot resume
/// its session: the turn starts fresh.
#[test]
fn a_standup_turn_after_the_harness_changed_starts_fresh() {
    let mut h = two("");
    h.jobs.change_harness();
    let (_, root) = opened_after(&mut h, Duration::from_secs(10 * 60));
    assert!(!turn(&h, OTHER, root.id).resumed);
    assert!(h.jobs.resumed().is_empty());
}
