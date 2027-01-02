//! `main:` waits at add time, and `--no-event` on timed reminders.

use super::*;
use crate::ports::github::{CommitCi, Release, WorkflowRun};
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
    world.code_host.set_history(vec![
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
    refused(on("d"), "is not a commit of main");
    refused(
        "main:example/other:green:aaaaaaa".to_string(),
        "the config names no repo",
    );
    // A later pass is a pass at the earlier commit too.
    world
        .code_host
        .set_history(vec![(sha("c"), CommitCi::Green), (sha("b"), ended())]);
    refused(on("b"), "main has passed there already, at ccccccc");
    assert_eq!(open(&world), held);
}

#[test]
fn a_wait_on_a_run_is_refused_once_it_ended_or_cannot_be_read_and_never_holds_a_merge() {
    let world = World::new("run-add");
    let put = |id: i64, conclusion: Option<&str>| {
        let run = WorkflowRun {
            id,
            attempt: 1,
            event: "workflow_dispatch".to_string(),
            branch: "main".to_string(),
            status: conclusion.map_or("queued", |_| "completed").to_string(),
            conclusion: conclusion.map(str::to_string),
            created_at: crate::types::Timestamp(0),
            url: format!("https://example.test/runs/{id}"),
        };
        world.code_host.put_workflow_run("load.yml", run);
    };
    put(1, None);
    put(2, Some("failure"));
    add(&world, "run:example/widgets:1:ended", &[]).unwrap();
    let refused = |when: &str, why: &str| {
        let error = add(&world, when, &[]).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    };
    refused(
        "run:example/widgets:2:ended",
        "run 2 ended: failure, https://example.test/runs/2",
    );
    refused("run:example/widgets:3:ended", "can't be read");
    refused("run:example/other:1:ended", "the config names no repo");
    world.code_host.fail_workflow_reads(true);
    refused("run:example/widgets:1:ended", "can't be read");
    assert_eq!(open(&world), 1);

    world.value(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ]);
    let error = world
        .yard(&[
            "ticket",
            "hold",
            "t-1",
            "--merge-only",
            "--why",
            "load runs",
            "--until",
            "run:example/widgets:1:ended",
            "--by",
            "surveyor",
        ])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("only a commitment waits for a run"),
        "{error}"
    );
}

#[test]
fn a_wait_on_a_release_is_refused_when_it_could_never_fire_or_already_has() {
    let world = World::new("release-add");
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let trigger = format!("release:{ticket}");
    let refused = |when: &str, why: &str| {
        let error = add(&world, when, &[]).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    };
    refused("release:t-99", "t-99");
    refused(&trigger, "example/widgets has no releases");
    refused(&format!("{trigger}:beta"), "release:<ticket>:nightly");

    let release = |tag: &str, prerelease: bool| Release {
        tag: tag.to_string(),
        sha: tag.to_string(),
        prerelease,
        published_at: None,
    };
    world.code_host.put_release(release("v1-rc", true), &["m1"]);
    add(&world, &trigger, &[]).unwrap();
    world
        .store
        .append_event(ticket, "merge.done", &serde_json::json!({"commit": "m1"}))
        .unwrap();
    // Only a form that counts pre-releases finds it released.
    add(&world, &trigger, &[]).unwrap();
    for form in [":prerelease", ":nightly"] {
        refused(
            &format!("{trigger}{form}"),
            "is already in the release v1-rc",
        );
    }
    world.code_host.fail_workflow_reads(true);
    refused(&trigger, "can't be read");
    assert_eq!(open(&world), 2);

    let hold = world
        .yard(&[
            "ticket",
            "hold",
            "t-1",
            "--merge-only",
            "--why",
            "shipping",
            "--until",
            &trigger,
            "--by",
            "surveyor",
        ])
        .unwrap_err()
        .to_string();
    assert!(
        hold.contains("only a commitment waits for a release"),
        "{hold}"
    );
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

    // An at: with seconds is accepted wherever one without is, with or without Z.
    // Seconds round up to the next minute, so the reminder never fires early.
    for when in ["at:2030-01-02T00:00:30Z", "at:2030-01-02T00:00:30"] {
        add(&world, when, &["--no-event", "seconds"]).unwrap();
    }
    assert_eq!(open(&world), 4);
    let triggers = world
        .yard(&["query", "SELECT trigger FROM commitments ORDER BY id"])
        .unwrap()
        .text;
    // The Z form is the UTC instant. A bare form is read in the host's zone, which the
    // store unit tests pin to a named zone; here both inputs must round to the minute.
    assert_eq!(triggers.matches("at:2030-01-02T").count(), 2, "{triggers}");
    assert!(triggers.contains("at:2030-01-02T00:01Z"), "{triggers}");

    // An ambiguous clock time stays refused, and the error shows one valid example.
    let ambiguous = add(&world, "at:1:00 pm PST", &["--no-event", "x"])
        .unwrap_err()
        .to_string();
    assert!(ambiguous.contains("at:2027-01-07T09:00"), "{ambiguous}");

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
