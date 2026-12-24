//! `main:` waits at add time, and `--no-event` on timed reminders.

use super::*;
use crate::ports::github::CommitCi;
use crate::types::CommitSha;

fn add(world: &World, when: &str, more: &[&str]) -> Result<Output, CliError> {
    let args = [
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        when,
        "--then",
        "look",
    ];
    world.yard(&[&args[..], more].concat())
}

fn open(world: &World) -> usize {
    let open = [crate::store::CommitmentState::Open];
    world.store.commitments(None, &open).unwrap().len()
}

#[test]
fn a_wait_on_main_is_added_until_main_has_passed_there() {
    let world = World::new("main-add");
    let sha = |c: &str| CommitSha(c.repeat(40));
    let ended = || CommitCi::Ended("failure".to_string());
    let running = CommitCi::Running("queued".to_string());
    world.github.set_history(vec![
        (sha("c"), running),
        (sha("b"), ended()),
        (sha("a"), CommitCi::Green),
    ]);
    let on = |c: &str| format!("main:example/widgets:green:{}", c.repeat(7));

    // Failed and unfinished runs leave something to wait for.
    add(&world, &on("b"), &[]).unwrap();
    add(&world, &on("c"), &[]).unwrap();
    let held = open(&world);
    let refused = |when: String, why: &str| {
        let error = add(&world, &when, &[]).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    };
    refused(on("a"), "main has passed there already, at aaaaaaa");
    refused(on("d"), "is not among the newest 100 commits of main");
    refused(
        "main:example/other:green:aaaaaaa".to_string(),
        "the config names no repo",
    );
    // A later pass is a pass at the earlier commit too.
    world
        .github
        .set_history(vec![(sha("c"), CommitCi::Green), (sha("b"), ended())]);
    refused(on("b"), "main has passed there already, at ccccccc");
    assert_eq!(open(&world), held);
}

#[test]
fn a_timed_reminder_says_what_it_waits_for() {
    let world = World::new("no-event");
    for when in ["in:5m", "at:2030-01-01T00:00Z"] {
        for more in [&[][..], &["--no-event", "  "], &["--on-time"]] {
            let error = add(&world, when, more).unwrap_err().to_string();
            for listed in [
                "--no-event",
                "ticket:<id>:ci_ended",
                "main:<owner>/<name>:green:<sha>",
                "deploy:done",
            ] {
                assert!(error.contains(listed), "{error}");
            }
            assert!(!error.contains("in:<n>m"), "{error}");
        }
    }
    let long = "x".repeat(401);
    assert!(add(&world, "in:5m", &["--no-event", &long]).is_err());
    assert_eq!(open(&world), 0);

    add(&world, "in:5m", &["--no-event", "the vendor's reply"]).unwrap();
    add(
        &world,
        "at:2030-01-01T00:00Z",
        &["--on-time", "--no-event", "the release day"],
    )
    .unwrap();
    let stored = world
        .yard(&["query", "SELECT no_event FROM commitments ORDER BY id"])
        .unwrap()
        .text;
    assert!(stored.contains("the vendor's reply"), "{stored}");
    assert!(stored.contains("the release day"), "{stored}");

    // Nothing but a one-time at: or in: takes it.
    for (when, more) in [
        ("post:post", &["--no-event", "x"][..]),
        ("every:1h", &["--repeat", "--no-event", "x"]),
    ] {
        let error = add(&world, when, more).unwrap_err().to_string();
        assert!(error.contains("one-time timed reminder"), "{error}");
    }
}

#[test]
fn a_repeating_reminder_needs_no_reason() {
    let mut world = World::new("every");
    world.config.roles.get_or_insert_default().insert(
        "surveyor".to_string(),
        crate::config::Role {
            max_tokens_per_day: Some(1_000_000),
            ..crate::config::Role::default()
        },
    );
    add(&world, "every:1h", &["--repeat"]).unwrap();
    assert_eq!(open(&world), 1);
}
