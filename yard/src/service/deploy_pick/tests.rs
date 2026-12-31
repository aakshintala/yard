//! `yard deploy pick` against a fake history of main's check runs: green,
//! red, in progress, none, and a rollback (D-555-1).

use super::*;
use crate::ports::github::fake::FakeCodeHost;
use crate::types::CommitSha;

const REPO: &str = "example/yard";

/// A full hash made of one hex digit.
fn sha(digit: char) -> String {
    std::iter::repeat_n(digit, 40).collect()
}

/// Main, newest first: `a` running, `b` queued, `c` red, `d` cancelled,
/// `e` with no run, `f` green, `0` green.
fn history() -> FakeCodeHost {
    let github = FakeCodeHost::new();
    github.set_history(vec![
        (CommitSha(sha('a')), CommitCi::Running("in_progress".into())),
        (CommitSha(sha('b')), CommitCi::Running("queued".into())),
        (CommitSha(sha('c')), CommitCi::Ended("failure".into())),
        (CommitSha(sha('d')), CommitCi::Ended("cancelled".into())),
        (CommitSha(sha('e')), CommitCi::Missing),
        (CommitSha(sha('f')), CommitCi::Green),
        (CommitSha(sha('0')), CommitCi::Green),
    ]);
    github
}

#[test]
fn source_fallback_only_uses_the_canonical_single_repo_or_explicit_setting() {
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, std::path::Path::new(".")).unwrap();
    assert_eq!(config.own_repo(), None);
    let canonical = text.replace("example/widgets", crate::config::YARD_REPO);
    let config = Config::parse(&canonical, std::path::Path::new(".")).unwrap();
    assert_eq!(config.own_repo(), Some(crate::config::YARD_REPO));
    let explicit = text.replacen(
        "[service]\n",
        "[service]\nown_repo = \"example/widgets\"\n",
        1,
    );
    let config = Config::parse(&explicit, std::path::Path::new(".")).unwrap();
    assert_eq!(config.own_repo(), Some("example/widgets"));
}

#[test]
fn release_selection_uses_published_commits_and_refuses_missing_or_ambiguous() {
    let published = vec![sha('a'), sha('b')];
    assert_eq!(
        pick_release(&published, None),
        Pick::Picked {
            sha: sha('a'),
            rollback_from: None
        }
    );
    assert_eq!(
        pick_release(&published, Some(&sha('b'))),
        Pick::Picked {
            sha: sha('b'),
            rollback_from: None
        }
    );
    assert!(matches!(
        pick_release(&published, Some(&sha('c'))),
        Pick::Refused { .. }
    ));
    assert!(matches!(
        pick_release(&[sha('a'), sha('a')], None),
        Pick::Refused { .. }
    ));
    assert!(matches!(pick_release(&[], None), Pick::Refused { .. }));
}

#[test]
fn with_no_commit_named_it_picks_the_newest_green_commit() {
    let github = history();
    let picked = pick(&github, REPO, None, None).unwrap();
    assert_eq!(
        picked,
        Pick::Picked {
            sha: sha('f'),
            rollback_from: None
        }
    );
    let out = output(REPO, picked);
    assert_eq!((out.code, out.text.as_str()), (0, sha('f').as_str()));
}

#[test]
fn a_named_green_commit_is_printed() {
    let github = history();
    let picked = pick(&github, REPO, Some(&sha('0')), None).unwrap();
    assert_eq!(
        picked,
        Pick::Picked {
            sha: sha('0'),
            rollback_from: None
        }
    );
}

#[test]
fn a_named_commit_that_is_not_green_is_refused_naming_its_state_and_the_last_green() {
    let github = history();
    let cases = [
        ('a', "has a full run not finished (in_progress)"),
        ('b', "has a full run not finished (queued)"),
        ('c', "has a full run that ended failure"),
        ('d', "has a full run that ended cancelled"),
        ('e', "has no full run on main"),
        // Not on main's list at all: no run on main at it.
        ('9', "has no full run on main"),
    ];
    for (digit, state) in cases {
        let picked = pick(&github, REPO, Some(&sha(digit)), None).unwrap();
        assert_eq!(
            picked,
            Pick::Refused {
                reason: format!("{} {state}", sha(digit)),
                last_green: Some(sha('f')),
            },
            "{digit}"
        );
        let out = output(REPO, picked);
        assert_eq!(out.code, 1);
        assert_eq!(
            out.text,
            format!(
                "refused: {} {state}; the last green commit is {}",
                sha(digit),
                sha('f')
            )
        );
    }
}

#[test]
fn with_no_green_commit_in_the_last_50_it_refuses() {
    let github = FakeCodeHost::new();
    let mut commits: Vec<(CommitSha, CommitCi)> = (0..LOOKBACK)
        .map(|n| {
            (
                CommitSha(format!("{n:040x}")),
                CommitCi::Ended("failure".into()),
            )
        })
        .collect();
    // A green commit past the 50th is not looked at.
    commits.push((CommitSha(sha('f')), CommitCi::Green));
    github.set_history(commits);
    let none = "no commit in main's last 50 has a passing full run; nothing to deploy";
    let picked = pick(&github, REPO, None, None).unwrap();
    assert_eq!(
        picked,
        Pick::Refused {
            reason: none.to_string(),
            last_green: None
        }
    );
    let out = output(REPO, picked);
    assert_eq!((out.code, out.text), (1, format!("refused: {none}")));
    // A named green commit past the 50th is refused the same way.
    let picked = pick(&github, REPO, Some(&sha('f')), None).unwrap();
    assert_eq!(
        picked,
        Pick::Refused {
            reason: none.to_string(),
            last_green: None
        }
    );
    let named = format!("{:040x}", 3);
    let picked = pick(&github, REPO, Some(&named), None).unwrap();
    assert_eq!(
        picked,
        Pick::Refused {
            reason: format!("{named} has a full run that ended failure; {none}"),
            last_green: None
        }
    );
}

#[test]
fn a_pick_older_than_the_running_build_says_it_is_a_rollback() {
    let github = history();
    // Running `a`, newer than the green `f`: still printed, with the line.
    let picked = pick(&github, REPO, None, Some("aaaaaaaa")).unwrap();
    assert_eq!(
        picked,
        Pick::Picked {
            sha: sha('f'),
            rollback_from: Some("aaaaaaaa".to_string())
        }
    );
    let out = output(REPO, picked);
    assert_eq!(out.code, 0);
    assert_eq!(
        out.text,
        format!("{}\nthis is a rollback from aaaaaaaa", sha('f'))
    );
    // Running `f` itself, or `0` older than it: no rollback.
    for running in ["ffffffff", "00000000"] {
        let picked = pick(&github, REPO, None, Some(running)).unwrap();
        assert_eq!(
            picked,
            Pick::Picked {
                sha: sha('f'),
                rollback_from: None
            },
            "{running}"
        );
    }
    // A named `0` is older than a running `f`.
    let picked = pick(&github, REPO, Some(&sha('0')), Some("ffffffff")).unwrap();
    assert_eq!(
        picked,
        Pick::Picked {
            sha: sha('0'),
            rollback_from: Some("ffffffff".to_string())
        }
    );
    // A running build not on main's list says nothing.
    let picked = pick(&github, REPO, None, Some("12345678")).unwrap();
    assert_eq!(
        picked,
        Pick::Picked {
            sha: sha('f'),
            rollback_from: None
        }
    );
}

#[test]
fn a_short_hash_is_refused_before_any_read() {
    let github = FakeCodeHost::new();
    let error = run(&github, REPO, Some("abc123")).unwrap_err();
    assert!(
        error.to_string().contains("not a full commit hash"),
        "{error}"
    );
}

/// The production path: `run` reads the build the binary was stamped with
/// (`build.rs` sets `YARD_BUILD` from the checkout's commit), and
/// `run_from` prints the rollback line for it.
#[test]
fn the_binary_is_stamped_with_its_commit_and_a_run_reports_the_rollback() {
    let in_git = crate::testing::command("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|out| out.status.success());
    if in_git {
        let build = running_build().expect("a build in a git checkout is stamped");
        assert!(build.len() >= 7 && build.chars().all(|c| c.is_ascii_hexdigit()));
    }
    let github = history();
    let out = run_from(&github, REPO, None, Some("aaaaaaaa")).unwrap();
    assert_eq!(out.code, 0);
    assert_eq!(
        out.text,
        format!("{}\nthis is a rollback from aaaaaaaa", sha('f'))
    );
}
