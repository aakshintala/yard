//! `yard ticket hold --external`.

use super::*;
use crate::ports::github::{ExternalIssue, ExternalState, IssueComment};

const ISSUE: &str = "https://github.com/other/tool/issues/7";
const PULL: &str = "https://github.com/other/tool/pull/8";

fn found(state: ExternalState) -> ExternalIssue {
    ExternalIssue {
        state,
        newest_comment: Some(IssueComment {
            author: "someone".to_string(),
            body: "looking".to_string(),
            url: format!("{ISSUE}#issuecomment-1"),
            created_at: Timestamp(5),
        }),
    }
}

fn world(name: &str) -> World {
    let world = World::on(
        name,
        &testing::full("yard.db").replace(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nsighting_logins = [\"tester\"]\n",
        ),
    );
    world.new_ticket("Work", &[]);
    for name in ["other/tool#7", "other/tool#8"] {
        world
            .code_host
            .set_external(name, found(ExternalState::Open));
    }
    world
}

fn hold(url: &str) -> [&str; 5] {
    ["ticket", "hold", "t-1", "--external", url]
}

fn ready(world: &World) -> usize {
    world.value(&["ticket", "ready"]).as_array().unwrap().len()
}

fn external(world: &World) -> Value {
    world.value(&["ticket", "show", "t-1", "--json"])["external"].clone()
}

/// The news cursor of each hold: nothing public reads it until the watch does.
fn baselines(world: &World) -> Vec<(i64, String)> {
    let database = rusqlite::Connection::open(&world.config.database).unwrap();
    let mut statement = database
        .prepare("SELECT comment_at, comment_url FROM external_holds ORDER BY number")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn sighting_refusal_precedes_external_read_and_writes() {
    let world = World::new("external-sighting-refused");
    world.new_ticket("Work", &[]);
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = world
        .yard(&["ticket", "hold", "t-1", "--sighting", "--external", ISSUE])
        .unwrap_err()
        .to_string();
    assert!(error.contains("sighting_logins"), "{error}");
    assert!(world.code_host.external_reads().is_empty());
    assert!(world.store.holds(TicketId(1)).unwrap().is_empty());
    assert_eq!(external(&world), json!([]));
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
}

#[test]
fn an_external_hold_keeps_the_state_and_time_of_its_read_until_cleared() {
    let world = world("external-hold");
    let read_at = world.store.now();
    let url = format!("{ISSUE}?tab=1#issuecomment-1");
    let issue = ["ticket", "hold", "t-1", "--external", &url];
    world.value(&[&issue[..], &["--external", PULL]].concat());

    let held = json!([
        {"url": ISSUE, "name": "other/tool#7", "state": "open", "checked_at": read_at.0},
        {"url": PULL, "name": "other/tool#8", "state": "open", "checked_at": read_at.0},
    ]);
    assert_eq!(external(&world), held);
    let newest = (5, format!("{ISSUE}#issuecomment-1"));
    assert_eq!(baselines(&world), [newest.clone(), newest.clone()]);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    assert!(shown.contains("\nwaiting on other/tool#7"), "{shown}");
    assert_eq!(ready(&world), 0);

    // Set again, it reads nothing and changes nothing.
    world.clock.advance(std::time::Duration::from_secs(1));
    let mut later = found(ExternalState::Open);
    later.newest_comment.as_mut().unwrap().created_at = Timestamp(9);
    world.code_host.set_external("other/tool#7", later);
    world.value(&hold(ISSUE));
    assert_eq!(external(&world), held);
    assert_eq!(baselines(&world), [newest.clone(), newest]);
    assert_eq!(world.code_host.external_reads().len(), 2);

    world.value(&["ticket", "hold", "t-1", "--clear", "--external", ISSUE]);
    assert_eq!(external(&world).as_array().unwrap().len(), 1);
    assert_eq!(ready(&world), 0);
    world.value(&["ticket", "hold", "t-1", "--clear"]);
    assert_eq!(external(&world), json!([]));
    assert_eq!(ready(&world), 1);
}

#[test]
fn a_date_hold_with_an_external_replies_with_the_full_time_it_starts() {
    let world = world("external-date-reply");
    let set = world
        .yard(&[
            "ticket",
            "hold",
            "t-1",
            "--until",
            "2027-01-07",
            "--external",
            ISSUE,
        ])
        .unwrap()
        .text;
    assert!(set.contains("held until 2027-01-07 12:00 am"), "{set}");
}

#[test]
fn each_refused_external_hold_writes_nothing() {
    let world = world("external-refusals");
    world
        .code_host
        .set_external("other/tool#9", found(ExternalState::Closed));
    world
        .code_host
        .set_external("other/tool#10", found(ExternalState::Merged));
    let before = world.store.events(TicketId(1)).unwrap().len();

    for (url, said) in [
        ("https://github.com/other/tool", "/issues/<n> or"),
        ("http://github.com/other/tool/issues/7", "/pull/<n>"),
        ("https://github.com/other/tool/issues/0", "/pull/<n>"),
        ("https://github.com/other/tool/issues/7/x", "/pull/<n>"),
        ("https://github.com/Example/Widgets/issues/7", "--issue 7"),
        ("https://github.com/other/tool/issues/9", "closed already"),
        ("https://github.com/other/tool/pull/10", "merged already"),
        ("https://github.com/other/tool/issues/11", "cannot read"),
    ] {
        // Beside a good URL and another hold: all or nothing.
        let args = [&hold(ISSUE)[..], &["--external", url, "--sighting"]].concat();
        let refused = world.yard(&args).unwrap_err().to_string();
        assert!(refused.contains(said), "{url}: {refused}");
    }
    world
        .store
        .claim(TicketId(1), "lane-a", std::time::Duration::from_secs(60))
        .unwrap();
    let claimed = world.store.events(TicketId(1)).unwrap().len();
    assert!(world.yard(&hold(ISSUE)).is_err());

    assert_eq!(external(&world), json!([]));
    let shown = world.value(&["ticket", "show", "t-1", "--json"]);
    assert_eq!(shown["holds"], json!([]));
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), claimed);
    assert!(claimed >= before);
}

/// `--why` with `--external` and a start hold: the reason is recorded on the
/// sighting hold and on the external hold, and a reason that is not one
/// line is refused before GitHub is read.
#[test]
fn a_reason_on_an_external_hold_is_recorded_and_checked() {
    let world = world("external-why");
    let reason = |sql: &str| {
        let database = rusqlite::Connection::open(&world.config.database).unwrap();
        database
            .query_row(sql, [], |row| row.get::<_, Option<String>>(0))
            .unwrap()
    };
    let args = [
        "ticket",
        "hold",
        "t-1",
        "--sighting",
        "--external",
        ISSUE,
        "--why",
        "waiting on the tool",
    ];
    world.value(&args);
    assert_eq!(
        reason("SELECT why FROM holds WHERE ticket_id = 1"),
        Some("waiting on the tool".to_string())
    );
    assert_eq!(
        reason("SELECT why FROM external_holds WHERE ticket_id = 1"),
        Some("waiting on the tool".to_string())
    );

    let reads = world.code_host.external_reads().len();
    let split = ["ticket", "hold", "t-1", "--sighting", "--external", PULL];
    let two_lines = [&split[..], &["--why", "two\nlines"]].concat();
    let refused = world.yard(&two_lines).unwrap_err().to_string();
    assert!(refused.contains("one line"), "{refused}");
    let long = "x".repeat(201);
    let too_long = [&split[..], &["--why", &long]].concat();
    assert!(world.yard(&too_long).is_err());
    assert_eq!(world.code_host.external_reads().len(), reads);
    assert_eq!(external(&world).as_array().unwrap().len(), 1);
}

#[test]
fn an_external_hold_leaves_a_parked_ticket_parked() {
    let world = parked_on_failed("external-parked", JobKind::Build);
    world
        .code_host
        .set_external("other/tool#7", found(ExternalState::Open));
    let park = || {
        let shown = world.value(&["ticket", "show", "t-1", "--json"]);
        (
            shown["park"].clone(),
            world.store.parked(TicketId(1)).unwrap(),
        )
    };
    let before = park();
    assert!(before.1);

    world.value(&hold(ISSUE));

    assert_eq!(park(), before);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    assert!(shown.contains("\nwaiting on other/tool#7"), "{shown}");
}
