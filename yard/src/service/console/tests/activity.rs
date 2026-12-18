//! `GET /api/activity` through a socket, from a store seeded with the shapes
//! of the fixture's rows: merges, parks, CI, a red main, the owner's writes
//! and the roles' posts, with yesterday's left out.

use std::time::Duration;

use super::tickets::{append, at, json_of, rebuilt, sha, ticket_n};
use super::*;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::store::{DecisionKind, NewPost, PostKind};
use crate::types::PrNumber;

fn post(
    world: &World,
    sender: &str,
    to: &str,
    kind: PostKind,
    ticket: Option<TicketId>,
    body: &str,
) -> i64 {
    world
        .store
        .new_post_tagged(
            &NewPost {
                sender: sender.to_string(),
                addressee: Some(to.to_string()),
                kind,
                ticket,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
        )
        .unwrap()
        .id
}

fn parked(reason: ParkReason, step: Step, seen: &str) -> Event {
    Event::Parked(ParkReport {
        step,
        reason,
        seen: seen.to_string(),
        logs: Vec::new(),
    })
}

#[test]
fn activity_merges_todays_events_and_posts_newest_first() {
    let world = world("activity", Duration::from_secs(5));
    let t35 = ticket_n(&world, 35, "example/yard", "Base check", "", None);
    let t38 = ticket_n(&world, 38, "example/yard", "Dispatcher", "", None);
    let t39 = ticket_n(&world, 39, "example/yard", "Base run", "", None);
    let t41 = ticket_n(&world, 41, "example/fiber", "Fade the notice", "", None);
    let t49 = ticket_n(&world, 49, "example/fiber", "Renamed panes", "", None);

    // Yesterday: none of it shows.
    at(&world, 1_796_160_000_000);
    append(&world, t35, &[Event::Pushed { commit: sha("a") }]);
    post(
        &world,
        "flywheel",
        "all",
        PostKind::Post,
        None,
        "Yesterday's report",
    );
    assert!(world.store.record_main("example/yard", true).unwrap());
    at(&world, 1_796_165_000_000);
    assert!(world.store.record_main("example/yard", false).unwrap());

    // Today, from 00:00 UTC at 1_796_169_600_000.
    at(&world, 1_796_197_200_000);
    post(
        &world,
        "switchyard",
        "all",
        PostKind::Alert,
        None,
        "Nightly backup pushed 03:00\nStore 41 MB",
    );
    at(&world, 1_796_200_260_000);
    world
        .store
        .record_decision(
            t39,
            DecisionKind::Team,
            "The base run uses the base branch's tip.",
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap();
    post(
        &world,
        "surveyor",
        "all",
        PostKind::Decision,
        Some(t39),
        &format!("D-{}-1: the base run uses the base branch's tip.", t39.0),
    );
    at(&world, 1_796_203_200_000);
    append(
        &world,
        t35,
        &[Event::Merged {
            pr: PrNumber(46),
            commit: sha("b"),
        }],
    );
    at(&world, 1_796_207_460_000);
    assert!(world.store.record_main("example/yard", true).unwrap());
    // Read red again: no second record.
    assert!(!world.store.record_main("example/yard", true).unwrap());
    post(
        &world,
        "flywheel",
        "owner",
        PostKind::Alert,
        None,
        "Red main on yard at the t-35 merge.",
    );
    at(&world, 1_796_208_180_000);
    assert!(world.store.record_main("example/yard", false).unwrap());
    at(&world, 1_796_209_320_000);
    append(
        &world,
        t49,
        &[parked(
            ParkReason::Questions,
            Step::Questions,
            "no doc settles it",
        )],
    );
    let question = post(
        &world,
        "surveyor",
        "owner",
        PostKind::Question,
        Some(t49),
        "What does a renamed tab show?",
    );
    at(&world, 1_796_211_600_000);
    post(
        &world,
        "owner",
        "surveyor",
        PostKind::Post,
        None,
        "Look at t-58 first.",
    );
    at(&world, 1_796_216_700_000);
    world
        .store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(t49),
            reply_to: Some(question),
            body: "Its new name.".to_string(),
        })
        .unwrap();
    at(&world, 1_796_219_340_000);
    append(&world, t41, &[Event::Pushed { commit: sha("c") }]);
    at(&world, 1_796_219_760_000);
    append(
        &world,
        t38,
        &[
            parked(ParkReason::MergeConflict, Step::MergeMain, "2 files"),
            Event::Unparked {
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
            },
        ],
    );
    post(
        &world,
        "flywheel",
        "owner",
        PostKind::Alert,
        Some(t38),
        "t-38 parked on a merge conflict. Lane agent started.",
    );
    // A role's plain post is on the board, not in the activity.
    at(&world, 1_796_220_360_000);
    post(
        &world,
        "flywheel",
        "all",
        PostKind::Post,
        None,
        "Next free slots: t-55",
    );
    at(&world, 1_796_221_000_000);

    let reply = json_of(&world, "/api/activity");
    rebuilt("activity.json", &reply);
    let rows: Vec<(i64, String, String, String)> = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let line = match &item["post"] {
                Value::Null => item["text"].as_str().unwrap().to_string(),
                post => post["lines"][0].as_str().unwrap().to_string(),
            };
            (
                item["at"].as_i64().unwrap(),
                item["source"].as_str().unwrap().to_string(),
                item["kind"].as_str().unwrap().to_string(),
                line,
            )
        })
        .collect();
    let row = |at: i64, source: &str, kind: &str, line: &str| {
        (at, source.to_string(), kind.to_string(), line.to_string())
    };
    assert_eq!(
        rows,
        [
            row(
                1_796_219_760_000,
                "yardd",
                "park",
                "t-38 parked: merge conflict with main (yard)"
            ),
            row(
                1_796_219_760_000,
                "yardd",
                "park",
                "t-38 unparked by flywheel"
            ),
            row(
                1_796_219_760_000,
                "flywheel",
                "alert",
                "t-38 parked on a merge conflict. Lane agent started."
            ),
            row(
                1_796_216_700_000,
                "yardd",
                "button",
                "You replied in a thread"
            ),
            row(
                1_796_211_600_000,
                "yardd",
                "button",
                "You left a note for surveyor"
            ),
            row(
                1_796_209_320_000,
                "yardd",
                "park",
                "t-49 parked: waiting on answers to its questions (fiber)"
            ),
            row(
                1_796_208_180_000,
                "yardd",
                "main",
                "Main on yard green again"
            ),
            row(
                1_796_207_460_000,
                "yardd",
                "main",
                "Main on yard red; merges held"
            ),
            row(
                1_796_207_460_000,
                "flywheel",
                "alert",
                "Red main on yard at the t-35 merge."
            ),
            row(
                1_796_203_200_000,
                "yardd",
                "merge",
                "t-35 merged, PR #46 (yard)"
            ),
            row(
                1_796_200_260_000,
                "surveyor",
                "decision",
                "D-39-1: the base run uses the base branch's tip."
            ),
            row(
                1_796_197_200_000,
                "switchyard",
                "alert",
                "Nightly backup pushed 03:00"
            ),
        ]
    );
    let decision = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "decision")
        .unwrap();
    assert_eq!(decision["ticket"], "t-39");
    assert_eq!(
        decision["post"]["decision"],
        json!({"id": "D-39-1", "ratified_by": "flywheel", "ratified_at": 1_796_200_260_000_i64})
    );
    let report = &reply["items"][11]["post"];
    assert_eq!(
        report["lines"],
        json!(["Nightly backup pushed 03:00", "Store 41 MB"])
    );
    assert_eq!(report["decision"], Value::Null);

    // `?all=1` brings back the push.
    let all = json_of(&world, "/api/activity?all=1");
    let ci: Vec<&Value> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "ci")
        .collect();
    assert_eq!(ci.len(), 1);
    assert_eq!(ci[0]["text"], "t-41 pushed; CI starts (fiber)");
    assert_eq!(all["items"].as_array().unwrap().len(), 13);
    rebuilt("activity-all.json", &all);
}

/// The lines of `/api/activity`'s items, newest first.
fn lines(world: &World) -> Vec<(i64, String)> {
    json_of(world, "/api/activity")["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let line = item["post"]["lines"][0].as_str().unwrap().to_string();
            (item["at"].as_i64().unwrap(), line)
        })
        .collect()
}

#[test]
fn activity_starts_today_at_midnight_in_the_clocks_zone() {
    let world = world("activity-zone", Duration::from_secs(5));
    // US Pacific in winter: 8 hours behind UTC, so the local day began at
    // 08:00 UTC (1_796_198_400_000), not 00:00 UTC (1_796_169_600_000).
    world.clock.set_utc_offset(-8 * 60 * 60 * 1000);
    // 07:40 UTC is 23:40 yesterday on the clock.
    at(&world, 1_796_197_200_000);
    post(
        &world,
        "switchyard",
        "all",
        PostKind::Alert,
        None,
        "Nightly backup pushed 03:00\nStore 41 MB",
    );
    // 09:00 UTC is 01:00 today on the clock.
    at(&world, 1_796_202_000_000);
    post(
        &world,
        "flywheel",
        "all",
        PostKind::Alert,
        None,
        "Next free slots: t-55",
    );
    at(&world, 1_796_221_000_000);

    assert_eq!(
        lines(&world),
        [(1_796_202_000_000, "Next free slots: t-55".to_string())]
    );

    // The same rows in UTC: both are today's.
    world.clock.set_utc_offset(0);
    assert_eq!(
        lines(&world),
        [
            (1_796_202_000_000, "Next free slots: t-55".to_string()),
            (1_796_197_200_000, "Nightly backup pushed 03:00".to_string()),
        ]
    );
}

/// A marked fix's merge through a red main is a `main` row on Activity, not
/// a post (t-697).
#[test]
fn a_marked_fix_passing_the_hold_is_an_activity_row_and_no_post() {
    let world = world("activity-hold", Duration::from_secs(5));
    let fix = ticket_n(&world, 7, "example/yard", "Fix main", "", None);
    world
        .store
        .set_fixes_main(fix, true, "surveyor", Some("test x fails on main"))
        .unwrap();
    world
        .store
        .record_hold_passed(fix, "merge")
        .unwrap()
        .unwrap();
    let posts = world.store.posts_since(crate::types::Timestamp(0)).unwrap();
    assert!(
        !posts
            .iter()
            .any(|post| post.sender == "yardd" && post.kind == PostKind::Post),
        "{posts:?}"
    );
    let reply = json_of(&world, "/api/activity");
    let row = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "main")
        .unwrap();
    assert_eq!(row["ticket"], "t-7");
    assert_eq!(
        row["text"],
        "t-7 merged while main is red, as its fix (marked by surveyor: test x fails on main)"
    );
}

/// A save no job laid over, found as the branch is deleted, is an Activity
/// row and no post (console-api.md, What `yardd` posts).
#[test]
fn an_unused_save_is_an_activity_row() {
    let world = world("activity-save", Duration::from_secs(5));
    let id = ticket_n(&world, 8, "example/yard", "Save", "", None);
    append(
        &world,
        id,
        &[Event::SaveUnused {
            commit: sha("abcdef0123456789"),
        }],
    );
    let reply = json_of(&world, "/api/activity");
    let row = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["ticket"] == "t-8")
        .unwrap();
    assert_eq!(row["kind"], "merge");
    assert_eq!(row["text"], "t-8 saved work abcdef0 was not used (yard)");
}
