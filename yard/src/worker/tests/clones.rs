//! A worker carrying out `clone_repo` and `remove_clone` through its runner
//! (t-3131).

use std::os::unix::fs::PermissionsExt;

use super::*;

/// The next `capacity`'s repos, and then the reply to `call`.
fn done(yardd: &mut FakeYardd, call: Message) -> Vec<String> {
    yardd.send(&call);
    let repos = yardd.until("the repos reported again", |line| match line {
        Message::Capacity { repos, .. } => Some(repos),
        Message::Error { error, .. } => panic!("{error:?}"),
        _ => None,
    });
    yardd.until("the reply", |line| match line {
        Message::Reply { .. } => Some(()),
        _ => None,
    });
    repos
}

#[test]
fn a_worker_answers_clone_and_remove_and_reports_its_repos_again() {
    let dir = crate::testing::temp_path("worker-clones");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let yard = dir.join("fake-yard");
    fs::write(&yard, "#!/bin/sh\necho ghs_read_only\n").unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();
    // A clone already there, so nothing is fetched from GitHub.
    for (name, origin) in [
        ("widgets", "git@github.com:example/widgets.git"),
        ("other", "https://github.com/someone/else.git"),
    ] {
        let clone = dir.join("worker/clones/example").join(name);
        fs::create_dir_all(&clone).unwrap();
        for args in [
            vec!["init", "--quiet"],
            vec!["remote", "add", "origin", origin],
        ] {
            let ran = crate::testing::command("git")
                .arg("-C")
                .arg(&clone)
                .args(args)
                .status()
                .unwrap();
            assert!(ran.success());
        }
    }
    let (_worker, _listener, mut yardd, _thread) =
        connected_with(&dir, 7200, |worker| worker.config.yard = yard);
    let clone = |id, name: &str| Message::CloneRepo {
        id,
        repo: format!("example/{name}"),
        github_token: None,
    };
    assert_eq!(
        done(&mut yardd, clone(1, "widgets")),
        ["example/other", "example/widgets"]
    );
    let Message::Error { error, .. } = yardd.call(clone(2, "other"), 2) else {
        panic!("a clone of another origin was taken");
    };
    let error = format!("{error:?}");
    assert!(error.contains("another origin"), "{error}");
    let remove = Message::RemoveClone {
        id: 3,
        repo: "example/widgets".to_string(),
    };
    assert_eq!(done(&mut yardd, remove), ["example/other"]);
}
