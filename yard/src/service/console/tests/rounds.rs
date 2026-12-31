//! `GET /api/rounds` through a socket: the missing-part notes counted per
//! filer as the ticket stores it (`docs/design/descriptions.md`, section 3).

use crate::StoreConfig;
use serde_json::json;

use super::tickets::{append, at, json_of};
use super::*;
use crate::conductor::Event;
use crate::ports::job_runner::Description;
use crate::service::holder;
use crate::store::{NewTicket, TicketKind};
use crate::types::{JobId, TicketId};

fn filed(world: &World, by: &str, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/repo".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: crate::types::Tier::Normal,
    };
    world.store.new_ticket_by(Some(by), &new).unwrap().id
}

fn passed(world: &World, id: TicketId, description: Description) {
    let asked = Event::QuestionsAsked {
        job: JobId(1),
        questions: Vec::new(),
        description,
        warning: None,
        node: None,
    };
    append(world, id, &[asked]);
}

#[test]
fn the_rounds_report_counts_missing_part_notes_per_filer_over_its_window() {
    let world = world("rounds-notes", Duration::from_secs(5));
    let old = filed(&world, "flywheel", "Old");
    passed(&world, old, Description::Problem);
    const DAY: i64 = 24 * 60 * 60 * 1000;
    at(&world, 1_000_000 + 8 * DAY);
    // `owner` is not a role: its note went to `unknown_filer`, and it is
    // counted under `owner`. `yardd` filed its ticket and got no note.
    for (by, description) in [
        ("surveyor", Description::Both),
        ("surveyor", Description::After),
        ("owner", Description::Problem),
        ("yardd", Description::Both),
        ("flywheel", Description::Ok),
    ] {
        let id = filed(&world, by, "New");
        passed(&world, id, description);
    }
    let merged = filed(&world, "flywheel", "Merged");
    // One fix round sent two findings the store has no cause for (each reads
    // as `implementation`), and one CI fix sent none: `implementation` is
    // one round of two, 50%, not 100%.
    for (name, payload) in [
        ("fix.done", json!({"findings": [901, 902]})),
        ("fix.done", json!({"node": "fix_ci"})),
        ("merge.done", json!({})),
    ] {
        world.store.append_event(merged, name, &payload).unwrap();
    }
    let one = json!([
        {"rounds": "0", "tickets": 0}, {"rounds": "1", "tickets": 0},
        {"rounds": "2", "tickets": 1}, {"rounds": "3", "tickets": 0},
        {"rounds": "4+", "tickets": 0},
    ]);
    assert_eq!(
        json_of(&world, "/api/rounds"),
        json!({
            "tickets": 1,
            "per_ticket": one,
            "by_cause": [{"cause": "implementation", "rounds": 1.0, "share": 50}],
            "description_notes": [
                {"filer": "surveyor", "notes": 2},
                {"filer": "owner", "notes": 1},
            ],
            "park_moves": [],
            "parks": [],
            // The CI fix ran at the `fix_ci` node: one round of it.
            "fix_ci_rounds": 1,
            "waits": [],
            "waits_from": 1_000_000 + DAY,
            "unassisted": {"count": 1, "total": 1},
            // No run of `yardd` recorded any of the window.
            "held": [],
            "unseen_secs": 7 * DAY / 1000,
            "held_from": 1_000_000 + DAY,
            "blocked": [],
            "blocked_from": 1_000_000 + DAY,
            // Its two fixes name no job: no model is known for either.
            "round_models": [
                {"ticket": merged, "round": 1, "model": null, "provider": null, "fallback": false},
                {"ticket": merged, "round": 2, "model": null, "provider": null, "fallback": false},
            ],
        })
    );
    // A wider window takes in the old ticket's note.
    assert_eq!(
        json_of(&world, "/api/rounds?days=30"),
        json!({
            "tickets": 1,
            "per_ticket": one,
            "by_cause": [{"cause": "implementation", "rounds": 1.0, "share": 50}],
            "description_notes": [
                {"filer": "surveyor", "notes": 2},
                {"filer": "flywheel", "notes": 1},
                {"filer": "owner", "notes": 1},
            ],
            "park_moves": [],
            "parks": [],
            "fix_ci_rounds": 1,
            "waits": [],
            // The window starts before the store did: the wait record
            // starts when the store was made.
            "waits_from": 1_000_000,
            "unassisted": {"count": 1, "total": 1},
            "held": [],
            "unseen_secs": 30 * DAY / 1000,
            "held_from": 1_000_000 + 8 * DAY - 30 * DAY,
            // The blocked record starts when its table was added.
            "blocked": [],
            "blocked_from": 1_000_000,
            "round_models": [
                {"ticket": merged, "round": 1, "model": null, "provider": null, "fallback": false},
                {"ticket": merged, "round": 2, "model": null, "provider": null, "fallback": false},
            ],
        })
    );
    for bad in ["days=0", "days=91", "days=x"] {
        let answer = owner_get(&world, &format!("/api/rounds?{bad}"));
        assert_eq!(status(&answer), "400", "{bad}");
    }
}

#[test]
fn the_rounds_report_gives_blocked_time_by_the_ticket_that_blocks() {
    let world = world("rounds-blocked", Duration::from_secs(5));
    const MINUTE: i64 = 60 * 1000;
    let blocker = filed(&world, "flywheel", "Blocker");
    let waiting = filed(&world, "flywheel", "Waiting");
    world.store.block(waiting, blocker).unwrap();
    at(&world, 1_000_000 + 90 * MINUTE);
    let report = json_of(&world, "/api/rounds");
    assert_eq!(
        report["blocked"],
        json!([{
            "ticket": blocker.to_string(),
            "title": "Blocker",
            "state": "open",
            "tickets": 1,
            "total_secs": 90 * 60,
            "sole_secs": 90 * 60,
        }])
    );
    assert_eq!(report["blocked_from"], 1_000_000);
}

/// A review on `id` that records one finding per cause, under a claim the
/// helper takes; the finding ids, in order.
pub(super) fn reviewed(
    world: &World,
    id: TicketId,
    causes: &[crate::store::Cause],
) -> Vec<crate::types::FindingId> {
    use super::tickets::{LEASE, sha};
    let holder = holder("box");
    if !world.store.is_claimed(id).unwrap() {
        world.store.claim(id, &holder, LEASE).unwrap();
    }
    let run = world.store.start_run(id, "box").unwrap();
    let job = world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Review)
        .unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder: &holder,
        lease: LEASE,
    };
    let bodies: Vec<(String, crate::store::Cause)> = causes
        .iter()
        .enumerate()
        .map(|(n, cause)| (format!("src/a.rs:{n}: wrong\nmore"), *cause))
        .collect();
    let (_, ids) = world
        .store
        .record_review(
            held,
            crate::store::ReviewKind::Code,
            &sha("a"),
            job.id,
            &bodies,
            |review, ids| {
                Event::Reviewed {
                    node: None,
                    job: job.id,
                    review,
                    commit: sha("a"),
                    findings: ids.to_vec(),
                    kind: crate::store::ReviewKind::Code,
                    causes: causes.to_vec(),
                }
                .to_row()
            },
        )
        .unwrap();
    ids
}

/// review-rounds.md RR6: three merged tickets of 0, 1 and 3 fix rounds fill
/// their buckets; a round sent two `implementation` findings and one
/// `test_gap` finding adds 0.7 and 0.3 to those rows; a ticket merged 8 days
/// ago is outside the default window; `days` above 90 is refused.
#[test]
fn the_rounds_report_buckets_tickets_and_splits_a_round_by_its_findings_causes() {
    use crate::store::Cause;

    let world = world("rounds-causes", Duration::from_secs(5));
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let fix = |id: TicketId, findings: &[crate::types::FindingId]| {
        world
            .store
            .append_event(id, "fix.done", &json!({ "findings": findings }))
            .unwrap();
    };
    let merge = |id: TicketId| {
        world
            .store
            .append_event(id, "merge.done", &json!({}))
            .unwrap();
    };
    // Merged 8 days before the read, with one `environment` round.
    let old = filed(&world, "surveyor", "Old");
    // `yardd` runs from the start; `old` waits on a lane from before the
    // window to 10 minutes after the read's day 8 begins.
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let lane_cap = crate::store::Waiting::new(crate::store::Reason::LaneCap)
        .on("box")
        .cause("unplaced");
    world.store.wait_set(old, &lane_cap).unwrap();
    let found = reviewed(&world, old, &[Cause::Environment]);
    fix(old, &found);
    merge(old);
    at(&world, 1_000_000 + 8 * DAY);

    let none = filed(&world, "surveyor", "No rounds");
    merge(none);
    let one = filed(&world, "surveyor", "One round");
    let found = reviewed(
        &world,
        one,
        &[Cause::Implementation, Cause::Implementation, Cause::TestGap],
    );
    fix(one, &found);
    merge(one);
    let three = filed(&world, "surveyor", "Three rounds");
    let found = reviewed(
        &world,
        three,
        &[Cause::SpecGap, Cause::SpecGap, Cause::Regression],
    );
    for id in &found {
        fix(three, &[*id]);
    }
    // `three` parked once for 20 minutes and was unparked by a role: of the
    // three merged, two are unassisted. `stuck` is still parked, 30
    // minutes at the read.
    const MINUTE: i64 = 60 * 1000;
    let start = 1_000_000 + 8 * DAY;
    let park = |id: TicketId, reason: &str| {
        world
            .store
            .append_event(id, "parked", &json!({ "reason": reason }))
            .unwrap();
    };
    park(three, "ci_failed");
    at(&world, start + 10 * MINUTE);
    world.store.wait_end(old).unwrap();
    at(&world, start + 20 * MINUTE);
    world
        .store
        .append_event(
            three,
            "unparked",
            &json!({"by": "flywheel", "note": "rerun it"}),
        )
        .unwrap();
    merge(three);
    let stuck = filed(&world, "surveyor", "Stuck");
    park(stuck, "questions");
    // GitHub waited on for 15 minutes by one ticket; a host still down,
    // with two.
    world.store.condition_hold("github", stuck).unwrap();
    // A ticket refused a job slot, holding its lane, 15 minutes at the read.
    let queued = filed(&world, "surveyor", "Queued");
    // `queued` is blocked by `stuck` from here to the read: 30 minutes, all
    // of it with `stuck` the only open blocker.
    world.store.block(queued, stuck).unwrap();
    at(&world, start + 35 * MINUTE);
    let job_cap = crate::store::Waiting::new(crate::store::Reason::JobCap)
        .on("box")
        .cause("placed")
        .holding(true);
    world.store.wait_set(queued, &job_cap).unwrap();
    world.store.condition_close("github").unwrap();
    world
        .store
        .condition_set("host:box", &[stuck, none], None)
        .unwrap();
    at(&world, start + 50 * MINUTE);

    let report = json_of(&world, "/api/rounds");
    super::tickets::rebuilt("rounds.json", &report);
    // Each stretch is clipped to the window; the open one counts to now.
    let window = 7 * DAY / 1000;
    assert_eq!(
        report["held"],
        json!([
            {"reason": "lane_cap", "host": "box", "tickets": 1,
             "total_secs": window - 40 * 60, "median_secs": window - 40 * 60,
             "p90_secs": window - 40 * 60, "peak_tickets": 1, "lane_secs": 0},
            {"reason": "job_cap", "host": "box", "tickets": 1,
             "total_secs": 900, "median_secs": 900, "p90_secs": 900,
             "peak_tickets": 1, "lane_secs": 900},
        ])
    );
    assert_eq!(
        report["blocked"],
        json!([{"ticket": stuck.to_string(), "title": "Stuck", "state": "open",
                "tickets": 1, "total_secs": 1800, "sole_secs": 1800}])
    );
    assert_eq!(report["unseen_secs"], 0);
    assert_eq!(report["held_from"], start + 50 * MINUTE - 7 * DAY);
    assert_eq!(report["tickets"], 3);
    assert_eq!(
        report["per_ticket"],
        json!([
            {"rounds": "0", "tickets": 1}, {"rounds": "1", "tickets": 1},
            {"rounds": "2", "tickets": 0}, {"rounds": "3", "tickets": 1},
            {"rounds": "4+", "tickets": 0},
        ])
    );
    // Four rounds: spec_gap 2, regression 1, implementation 2/3, test_gap 1/3.
    assert_eq!(
        report["by_cause"],
        json!([
            {"cause": "spec_gap", "rounds": 2.0, "share": 50},
            {"cause": "regression", "rounds": 1.0, "share": 25},
            {"cause": "implementation", "rounds": 0.7, "share": 17},
            {"cause": "test_gap", "rounds": 0.3, "share": 8},
        ])
    );
    assert_eq!(
        report["parks"],
        json!([
            {"reason": "ci_failed", "count": 1, "median_secs": 1200, "p90_secs": 1200, "repeat_share": 0, "total_secs": 1200},
            {"reason": "questions", "count": 1, "median_secs": 1800, "p90_secs": 1800, "repeat_share": 0, "total_secs": 1800},
        ])
    );
    assert_eq!(
        report["waits"],
        json!([
            {"condition": "github", "opened": 1, "open_secs": 900, "peak_tickets": 1},
            {"condition": "host:box", "opened": 1, "open_secs": 900, "peak_tickets": 2},
        ])
    );
    assert_eq!(report["unassisted"], json!({"count": 2, "total": 3}));
    // A wider window takes in the old ticket and its round.
    let wide = json_of(&world, "/api/rounds?days=9");
    assert_eq!(wide["unassisted"], json!({"count": 3, "total": 4}));
    assert_eq!(wide["tickets"], 4);
    // Five rounds; `environment` ties `regression` and sorts first by name.
    assert_eq!(
        wide["by_cause"][1],
        json!({"cause": "environment", "rounds": 1.0, "share": 20})
    );
    let answer = owner_get(&world, "/api/rounds?days=91");
    assert_eq!(status(&answer), "400");
}

/// review-rounds.md section 1e on `GET /api/tickets/{id}`: the fix rounds,
/// each finding's cause and the rounds it was raised and closed in, and each
/// round's causes split per finding sent.
#[test]
fn a_ticket_shows_its_rounds_each_findings_cause_and_each_rounds_causes() {
    use super::tickets::{LEASE, sha};
    use crate::store::{Cause, Verdict};

    let world = world("ticket-rounds", Duration::from_secs(5));
    let id = filed(&world, "surveyor", "Rounds");
    let found = reviewed(
        &world,
        id,
        &[Cause::Implementation, Cause::Implementation, Cause::TestGap],
    );
    let fix = |round: u32, sent: &[crate::types::FindingId]| {
        let fixed = Event::Fixed {
            job: JobId(1),
            commit: sha("b"),
            round,
            report: None,
            findings: sent.to_vec(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        };
        append(&world, id, &[fixed]);
    };
    fix(1, &found);
    // The verify closes the first two, keeps the third and adds a P1 in the
    // fix diff, a `regression`.
    let holder = holder("box");
    let held = crate::store::Held {
        ticket: id,
        holder: &holder,
        lease: LEASE,
    };
    let run = world.store.start_run(id, "box").unwrap();
    let job = world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Verify)
        .unwrap()
        .id;
    let verdict = Verdict {
        commit: &sha("b"),
        job,
        sent: &found,
        open: &found[2..],
        surveyor: &[],
        blocks_main: &[],
        new: &["src/a.rs:9: the fix leaks a handle".to_string()],
        preexisting: &[],
        causes: &[],
        elsewhere: &[],
        branch: &[],
    };
    let added = world
        .store
        .record_verify(held, verdict, |open, _, causes, unsent| {
            Event::Verified {
                job,
                commit: sha("b"),
                open: open.to_vec(),
                surveyor: Vec::new(),
                causes: causes.clone(),
                reading: None,
                unquoted: Vec::new(),
                node: None,
                warning: None,
                failed: Vec::new(),
                refused: Vec::new(),
                unsent: unsent.to_vec(),
            }
            .to_row()
        })
        .unwrap();
    fix(2, &[found[2], added[0]]);

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["rounds"], 2);
    let finding = |n: usize, cause: &str, state: &str, raised: u32, closed: Value| {
        let id = if n < 3 { found[n] } else { added[0] };
        let text = if n < 3 {
            format!("src/a.rs:{n}: wrong")
        } else {
            "src/a.rs:9: the fix leaks a handle".to_string()
        };
        json!({"id": id.0, "cause": cause, "state": state, "text": text,
               "raised": raised, "closed": closed})
    };
    assert_eq!(
        one["findings"],
        json!([
            finding(0, "implementation", "closed", 0, json!(1)),
            finding(1, "implementation", "closed", 0, json!(1)),
            finding(2, "test_gap", "open", 0, Value::Null),
            finding(3, "regression", "open", 1, Value::Null),
        ])
    );
    let causes = &one["round_causes"];
    assert_eq!(causes[0]["round"], 1);
    assert_eq!(causes[0]["causes"][0]["cause"], "implementation");
    assert!((causes[0]["causes"][0]["share"].as_f64().unwrap() - 2.0 / 3.0).abs() < 1e-9);
    assert_eq!(causes[0]["causes"][1]["cause"], "test_gap");
    assert!((causes[0]["causes"][1]["share"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-9);
    assert_eq!(
        causes[1],
        json!({"round": 2, "causes": [
            {"cause": "test_gap", "share": 0.5},
            {"cause": "regression", "share": 0.5},
        ]})
    );
}

/// A verify is sent every finding open when it starts, not only the ones the
/// last fix named: a retried verify closes the regression the first one added,
/// and that closure shows in the round it happened in (1336, 1339).
#[test]
fn a_retried_verify_closes_the_regression_the_first_one_added() {
    use super::tickets::{LEASE, sha};
    use crate::store::{Cause, Verdict};

    let world = world("ticket-retried-verify", Duration::from_secs(5));
    let id = filed(&world, "surveyor", "Retried");
    let found = reviewed(&world, id, &[Cause::Implementation]);
    let fixed = Event::Fixed {
        job: JobId(1),
        commit: sha("b"),
        round: 1,
        report: None,
        findings: found.clone(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    };
    append(&world, id, &[fixed]);
    let holder = holder("box");
    let held = crate::store::Held {
        ticket: id,
        holder: &holder,
        lease: LEASE,
    };
    let run = world.store.start_run(id, "box").unwrap();
    let verify =
        |sent: &[crate::types::FindingId], open: &[crate::types::FindingId], new: &[String]| {
            let job = world
                .store
                .new_job(run, id, crate::ports::job_runner::JobKind::Verify)
                .unwrap()
                .id;
            let verdict = Verdict {
                commit: &sha("b"),
                job,
                sent,
                open,
                surveyor: &[],
                blocks_main: &[],
                new,
                preexisting: &[],
                causes: &[],
                elsewhere: &[],
                branch: &[],
            };
            world
                .store
                .record_verify(held, verdict, |open, _, causes, unsent| {
                    Event::Verified {
                        job,
                        commit: sha("b"),
                        open: open.to_vec(),
                        surveyor: Vec::new(),
                        causes: causes.clone(),
                        reading: None,
                        unquoted: Vec::new(),
                        node: None,
                        warning: None,
                        failed: Vec::new(),
                        refused: Vec::new(),
                        unsent: unsent.to_vec(),
                    }
                    .to_row()
                })
                .unwrap()
        };
    // The first verify keeps the finding and adds a regression; the retry,
    // sent both, closes the regression and keeps the finding.
    let added = verify(&found, &found, &["src/a.rs:9: a leak".to_string()]);
    verify(&[found[0], added[0]], &found, &[]);

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["findings"][1]["id"], added[0].0);
    assert_eq!(one["findings"][1]["state"], "closed");
    assert_eq!(one["findings"][1]["closed"], 1);
    assert_eq!(one["findings"][0]["closed"], Value::Null);
}

#[test]
fn the_reports_reads_the_app_makes_are_served() {
    let world = world("reports-reads", Duration::from_secs(5));
    assert_eq!(json_of(&world, "/api/reports/standing"), json!([]));
    let week = json_of(&world, "/api/reports?range=week");
    assert_eq!(week["days"].as_array().map(Vec::len), Some(7), "{week}");
}
