//! Real-process paths through a reminder and a temporary GitHub outage.

use std::process::Stdio;
use std::time::Duration;

use crate::test_clock::TestClock;

use super::deploy::{with_role, yard};
use super::hermetic;
use super::pass::{Held, Model, Pass};

#[test]
fn a_reminder_fires_once_and_wait_returns_on_a_new_post() {
    let mut pass = with_role("reminder-wait", Held::Nothing);
    // This case tests reminders and waits, not the unset activation-check
    // alert to the example config's unknown filer (surveyor).
    pass.rig
        .yard
        .edit_config(|text| text.replacen("[jobs]\n", "[jobs]\nactivation_check = []\n", 1));
    let root = pass.rig.yard.root.path().to_path_buf();
    let mut clock = TestClock::new(&root);
    pass.rig
        .yard
        .start_with(&[("YARD_TEST_CLOCK", &root.join("clock"))]);
    let add = yard(
        &pass,
        &[
            "commitment",
            "add",
            "--role",
            "flywheel",
            "--when",
            "in:1m",
            "--then",
            "check the release",
            "--no-event",
            "the release",
            "--on-time",
        ],
    );
    assert!(add.status.success(), "{add:?}\n{}", pass.logs());
    let counts = || {
        let db = rusqlite::Connection::open(&pass.rig.yard.config.database).unwrap();
        db.query_row(
            "SELECT fires FROM commitments WHERE role = 'flywheel' AND text = 'check the release'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(counts(), 0);
    // `in:1m` is rounded up to the whole minute, so it is due in up to 2m.
    clock.skip(Duration::from_secs(121));
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(10),
            || {
                clock.skip(Duration::from_secs(1));
                counts() == 1
            },
            || {}
        ),
        "reminder did not fire\n{}",
        pass.logs()
    );
    let mut wait = hermetic::command(env!("CARGO_BIN_EXE_yard"));
    wait.arg("--config")
        .arg(root.join("yard.toml"))
        .args(["wait", "--for", "surveyor", "--after", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    clock.command(&mut wait);
    let mut child = wait.spawn().unwrap();
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(10),
            || {
                let db = rusqlite::Connection::open(&pass.rig.yard.config.database).unwrap();
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM waiters WHERE name = 'surveyor' AND closed_at IS NULL)",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap()
            },
            || {}
        ),
        "yard wait did not open\n{}",
        pass.logs()
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "yard wait returned before the post"
    );
    let post = yard(
        &pass,
        &[
            "post",
            "--from",
            "flywheel",
            "--ask",
            "surveyor",
            "--kind",
            "post",
            "--text",
            "The release is ready.",
        ],
    );
    assert!(post.status.success(), "{post:?}");
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(10),
            || child.try_wait().unwrap().is_some(),
            || {}
        ),
        "yard wait did not return"
    );
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("The release is ready."),
        "{output:?}"
    );
    clock.skip(Duration::from_secs(60));
    assert_eq!(counts(), 1);
}

#[test]
fn a_ticket_retries_a_github_outage_and_merges_once() {
    let mut pass = Pass::new("github-outage", Held::Nothing, Model::default());
    let root = pass.rig.yard.root.path().to_path_buf();
    let mut clock = TestClock::new(&root);
    pass.open();
    pass.rig
        .yard
        .start_with(&[("YARD_TEST_CLOCK", &root.join("clock"))]);
    pass.rig.start_runner();
    pass.rig.start_worker();
    pass.rig.wait_registered();
    pass.code_host.set_offline(true);
    let ticket = pass.ticket();
    let list = yard(&pass, &["ticket", "list"]);
    assert!(list.status.success(), "{list:?}");
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(30),
            || pass
                .code_host
                .refused()
                .iter()
                .any(|s| s.ends_with("-> 503")),
            || {}
        ),
        "no outage observed\n{}",
        pass.report(ticket)
    );
    pass.code_host.set_offline(false);
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(120),
            || {
                clock.skip(Duration::from_secs(1));
                pass.standing(ticket).as_deref() == Some("merged")
            },
            || {}
        ),
        "ticket did not merge\n{}",
        pass.report(ticket)
    );
    let pulls = pass.code_host.pulls();
    assert_eq!(pulls.len(), 1, "{pulls:?}");
    assert!(pulls[0].merged.is_some(), "{pulls:?}");
    let jobs = pass.rig.jobs_of(ticket);
    for job in &jobs {
        assert_eq!(
            jobs.iter().filter(|other| other.kind == job.kind).count(),
            1,
            "{}",
            pass.report(ticket)
        );
    }
    let remote = pass.code_host.state().remote().to_path_buf();
    assert_eq!(
        super::github::git(&remote, &["show", "main:widget.txt"]).as_deref(),
        Some("built\n")
    );
}
