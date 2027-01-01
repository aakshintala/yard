use std::os::unix::fs::PermissionsExt as _;

use super::*;
use crate::store::Store;

fn source(dir: &Path, repo: Option<&str>, repos: &[Known]) -> Result<Option<Source>, CliError> {
    source_with(dir, repo, repos, &|_| panic!("unexpected copy"))
}

fn source_of(reference: &str, quote: &str) -> FindSource {
    FindSource {
        reference: reference.to_string(),
        quote: quote.to_string(),
    }
}

fn found(sources: Vec<FindSource>) -> Found {
    Found {
        found: true,
        answer: "It is 3.".to_string(),
        sources,
    }
}

#[test]
fn a_quote_is_checked_against_the_clone_and_its_line_put_right() {
    let dir = Scratch::new().unwrap();
    std::fs::write(dir.0.join("a.rs"), "one\nconst   N: u8 = 3;\n").unwrap();
    let clone = Some((dir.0.as_path(), "0123456789abcdef"));
    let (text, shown) = answer(&found(vec![source_of("a.rs:9", "const N: u8 = 3;")]), clone);
    assert_eq!(shown, [source_of("a.rs:2", "const N: u8 = 3;")]);
    assert_eq!(
        text,
        format!("It is 3.\na.rs:2: \"const N: u8 = 3;\"\nRead at main 0123456789ab. {RULING}")
    );
    for wrong in [
        source_of("a.rs:2", "const N: u8 = 4;"),
        source_of("../a.rs:2", "one"),
        source_of("b.rs:1", "one"),
    ] {
        let (text, shown) = answer(&found(vec![wrong]), clone);
        assert!(text.starts_with("not found (the finder's quotes"), "{text}");
        assert!(shown.is_empty());
    }
}

#[test]
fn an_answer_is_cut_to_its_limit_and_without_a_find_says_not_found() {
    let long = "x ".repeat(2000);
    let many = found(vec![source_of("t-7", &long); 20]);
    let many = Found {
        answer: long.clone(),
        ..many
    };
    let (text, shown) = answer(&many, None);
    assert!(text.chars().count() <= ANSWER_CHARS);
    assert!(!shown.is_empty() && shown.len() < 20);
    assert!(text.ends_with(RULING));
    let none = Found {
        found: false,
        ..found(vec![source_of("t-7", "a line")])
    };
    assert_eq!(answer(&none, None).0, "not found");
}

#[test]
fn the_finder_runs_on_haiku_with_reads_only_and_reports_its_cost() {
    let dir = Scratch::new().unwrap();
    let program = dir.0.join("claude");
    std::fs::write(
        &program,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s ' \"$@\" >args\necho \"$YARD_CONFIG $YARD_DELEGATED\" >>args\n\
         echo '{\"total_cost_usd\":0.0123,\"structured_output\":\
         {\"found\":true,\"answer\":\"yes\",\"sources\":[]}}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = Some(Path::new("yard.toml"));
    let reply = run(&program, config, &dir.0, "q").unwrap();
    assert_eq!(reply.cost_micro_usd, Some(12_300));
    assert!(reply.found.found);
    let args = std::fs::read_to_string(dir.0.join("args")).unwrap();
    for part in [
        "--model claude-haiku-5-5",
        "--restricted",
        "--tools Read,Grep,Glob,Bash",
        "--permission-mode dontAsk",
        "Bash(yard ticket show:*)",
    ] {
        assert!(args.contains(part), "{part}: {args}");
    }
    let config = std::env::current_dir().unwrap().join("yard.toml");
    assert!(
        args.ends_with(&format!("{} 1\n", config.display())),
        "{args}"
    );
}

#[test]
fn find_git_enforces_durable_settings() {
    let dir = Scratch::new().unwrap();
    assert_eq!(
        git(&dir.0, &["config", "--get", "core.fsync"]).as_deref(),
        Some("committed")
    );
    assert_eq!(
        git(&dir.0, &["config", "--get", "core.fsyncMethod"]).as_deref(),
        Some("batch")
    );
}

#[test]
fn a_find_clones_main_and_not_the_work_in_progress() {
    let dir = Scratch::new().unwrap();
    let at = |args: &[&str]| {
        let mut all = vec!["-c", "user.name=t", "-c", "user.email=t"];
        all.extend(args);
        git(&dir.0, &all).unwrap()
    };
    at(&["init", "-q", "-b", "trunk"]);
    std::fs::write(dir.0.join("a"), "main\n").unwrap();
    at(&["add", "a"]);
    at(&["commit", "-qm", "one"]);
    at(&["checkout", "-qb", "work"]);
    std::fs::write(dir.0.join("a"), "work\n").unwrap();
    at(&["commit", "-qam", "two"]);
    // A repository no config names is refused, not read at a guessed branch.
    let refused = source(&dir.0, None, &[]).map(|_| ()).unwrap_err();
    assert!(refused.to_string().contains("no base branch"), "{refused}");
    at(&["remote", "add", "origin", "https://example.invalid/o/r.git"]);
    let known = Known {
        name: "o/r".to_string(),
        base: "trunk".to_string(),
        clone: dir.0.clone(),
    };
    let source = source(&dir.0, None, &[known]).unwrap().unwrap();
    let (clone, _) = source.at_main().unwrap();
    assert_eq!(
        std::fs::read_to_string(clone.0.join("a")).unwrap(),
        "main\n"
    );
    // With no commit of the base branch here, the work is not read for it.
    at(&["branch", "-qD", "trunk"]);
    let refused = source.at_main().map(|_| ()).unwrap_err().to_string();
    assert!(refused.contains("no commit of trunk to read"), "{refused}");
}

#[test]
fn public_copies_are_reused_refreshed_and_published_atomically() {
    let origin = Scratch::new().unwrap();
    let home = Scratch::new().unwrap();
    let outside = Scratch::new().unwrap();
    let commit = |text: &str| {
        std::fs::write(origin.0.join("a"), text).unwrap();
        git(&origin.0, &["add", "a"]).unwrap();
        git(
            &origin.0,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t",
                "commit",
                "-qm",
                text,
            ],
        )
        .unwrap();
    };
    git(&origin.0, &["init", "-q", "-b", "trunk"]).unwrap();
    commit("one");
    let known = Known {
        name: "o/r".into(),
        base: "trunk".into(),
        clone: outside.0.join("missing"),
    };
    let url = origin.0.to_str().unwrap();
    let select = || {
        source_with(
            &outside.0,
            Some("o/r"),
            std::slice::from_ref(&known),
            &|k| public_copy(k, &home.0, url),
        )
        .unwrap()
        .unwrap()
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(select);
        let b = scope.spawn(select);
        for source in [a.join().unwrap(), b.join().unwrap()] {
            let (snapshot, _) = source.at_main().unwrap();
            assert_eq!(
                std::fs::read_to_string(snapshot.0.join("a")).unwrap(),
                "one"
            );
        }
    });
    assert_eq!(
        std::fs::read_dir(home.0.join("clones/o")).unwrap().count(),
        1
    );
    commit("two");
    let source = select();
    let (snapshot, _) = source.at_main().unwrap();
    assert_eq!(
        std::fs::read_to_string(snapshot.0.join("a")).unwrap(),
        "two"
    );
}

#[test]
fn a_private_copy_refreshes_with_its_read_only_credential() {
    const CHILD: &str = "YARD_TEST_PRIVATE_REFRESH";
    // hermetic: this variable is set only for the child this test starts.
    if let Some(home) = std::env::var_os(CHILD) {
        let source = Source {
            name: "o/r".into(),
            path: Path::new(&home).join("copy"),
            main: "trunk".into(),
        };
        let (snapshot, _) = source.at_main_with_token(Some("read-token")).unwrap();
        assert_eq!(
            std::fs::read_to_string(snapshot.0.join("a")).unwrap(),
            "two"
        );
        assert!(Path::new(&home).join("fetch-used-credential").exists());
        return;
    }
    let dir = Scratch::new().unwrap();
    let origin = dir.0.join("origin");
    std::fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "trunk"]).unwrap();
    let commit = |text: &str| {
        std::fs::write(origin.join("a"), text).unwrap();
        git(&origin, &["add", "a"]).unwrap();
        git(
            &origin,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t",
                "commit",
                "-qm",
                text,
            ],
        )
        .unwrap();
    };
    commit("one");
    let copy = dir.0.join("copy");
    git(
        &dir.0,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            copy.to_str().unwrap(),
        ],
    )
    .unwrap();
    commit("two");
    let real_git = Process::new("which").arg("git").output().unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let wrapper = dir.0.join("git");
    std::fs::write(&wrapper, format!(
        "#!/bin/sh\nfetch=no\nhelper=no\nfor arg do\n  case \"$arg\" in fetch) fetch=yes;; credential.helper=*!*credential) helper=yes;; esac\ndone\nif [ \"$fetch\" = yes ]; then\n  [ \"$YARD_GIT_TOKEN\" = read-token ] && [ \"$helper\" = yes ] || exit 1\n  /usr/bin/touch '{}/fetch-used-credential'\nfi\nexec '{}' \"$@\"\n",
        dir.0.display(), real_git.trim()
    )).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = crate::testing::command(std::env::current_exe().unwrap())
        .arg("a_private_copy_refreshes_with_its_read_only_credential")
        .env(CHILD, &dir.0)
        .env("PATH", &dir.0)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn failed_or_unserved_repository_never_leaves_a_copy() {
    let home = Scratch::new().unwrap();
    let outside = Scratch::new().unwrap();
    let known = Known {
        name: "o/r".into(),
        base: "main".into(),
        clone: outside.0.join("missing"),
    };
    let copy = |k: &Known| public_copy(k, &home.0, "/missing/repository");
    let error = source_with(&outside.0, Some("o/r"), std::slice::from_ref(&known), &copy)
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("Check the network") && error.contains("private"),
        "{error}"
    );
    assert_eq!(
        std::fs::read_dir(home.0.join("clones/o")).unwrap().count(),
        0
    );
    let error = source_with(&outside.0, Some("other/repo"), &[known], &|_| {
        panic!("unserved repo was cloned")
    })
    .err()
    .unwrap()
    .to_string();
    assert!(error.contains("not served"), "{error}");
}

#[test]
fn public_clone_never_invokes_inherited_askpass() {
    const CHILD: &str = "YARD_TEST_PUBLIC_ASKPASS_HOME";
    // hermetic: the child has its own PATH and askpass, leaving other tests untouched
    if let Some(home) = std::env::var_os(CHILD) {
        let known = Known {
            name: "o/r".into(),
            base: "main".into(),
            clone: PathBuf::new(),
        };
        assert!(public_copy(&known, Path::new(&home), "https://example.invalid/o/r").is_err());
        return;
    }
    let dir = Scratch::new().unwrap();
    let real_git = Process::new("which").arg("git").output().unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let wrapper = dir.0.join("git");
    std::fs::write(&wrapper, format!(
        "#!/bin/sh\nprintf 'protocol=https\\nhost=example.invalid\\n\\n' | '{}' -c credential.helper= -c core.askPass= credential fill\nexit 1\n",
        real_git.trim()
    )).unwrap();
    let askpass = dir.0.join("askpass");
    let marker = dir.0.join("invoked");
    std::fs::write(
        &askpass,
        format!(
            "#!/bin/sh\necho invoked > '{}'\necho secret\n",
            marker.display()
        ),
    )
    .unwrap();
    for path in [&wrapper, &askpass] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = crate::testing::command(std::env::current_exe().unwrap())
        .arg("public_clone_never_invokes_inherited_askpass")
        .env(CHILD, &dir.0)
        .env("PATH", &dir.0)
        .env("GIT_ASKPASS", &askpass)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!marker.exists(), "the clone invoked inherited askpass");
}

#[test]
fn a_private_copy_retries_with_yards_read_only_credential() {
    const CHILD: &str = "YARD_TEST_PRIVATE_COPY_HOME";
    // hermetic: this variable is set only for the child this test starts.
    if let Some(home) = std::env::var_os(CHILD) {
        let known = Known {
            name: "o/r".into(),
            base: "main".into(),
            clone: PathBuf::new(),
        };
        let path = copy_for_find(
            &known,
            Path::new(&home),
            "https://github.com/o/r.git",
            &|| Ok("read-token".into()),
        )
        .unwrap();
        assert!(path.join(".git").is_dir());
        return;
    }
    let dir = Scratch::new().unwrap();
    let wrapper = dir.0.join("git");
    std::fs::write(&wrapper, "#!/bin/sh\n[ \"$YARD_GIT_TOKEN\" = read-token ] || exit 1\nhelper=no\nfor arg do\n  case \"$arg\" in credential.helper=*!*credential) helper=yes;; esac\n  last=$arg\ndone\n[ \"$helper\" = yes ] || exit 1\n/bin/mkdir \"$last/.git\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = crate::testing::command(std::env::current_exe().unwrap())
        .arg("a_private_copy_retries_with_yards_read_only_credential")
        .env(CHILD, &dir.0)
        .env("PATH", &dir.0)
        .env_remove("YARD_GIT_TOKEN")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn a_use_is_recorded_listed_to_its_asker_and_marked_when_its_source_is_read() {
    let store = Store::in_memory(std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1000)),
    ))
    .unwrap();
    let args = FindArgs {
        question: None,
        ticket: None,
        repo: None,
        uses: false,
        may: false,
        record: Some(Box::new(NewFind {
            session: Some("s-1".to_string()),
            activation: None,
            ticket: None,
            repo: None,
            question: "what is N?".to_string(),
            answer: "3".to_string(),
            cost_micro_usd: Some(12_300),
            ms: 40,
            sources: vec![source_of("a.rs:2", "N = 3")],
        })),
    };
    let may = FindArgs {
        may: true,
        record: None,
        ..args.clone()
    };
    assert!(may.only_reads() && !may.asks() && !args.only_reads());
    // yardd says where its repositories are, for a caller with no config.
    let clones = Scratch::new().unwrap();
    let yardds = Known {
        name: "o/only".to_string(),
        base: "trunk".to_string(),
        clone: clones.0.clone(),
    };
    let said = stored(&store, std::slice::from_ref(&yardds), &may).unwrap();
    let repos: Vec<Known> = serde_json::from_value(said.value).unwrap();
    let outside = Scratch::new().unwrap();
    for repo in [None, Some("o/only")] {
        let source = source(&outside.0, repo, &repos).unwrap().unwrap();
        assert_eq!((source.main.as_str(), &source.path), ("trunk", &clones.0));
    }
    stored(&store, &[], &args).unwrap();
    let list = FindArgs {
        uses: true,
        record: None,
        ..args
    };
    assert!(list.only_reads());
    let text = stored(&store, &[], &list).unwrap().text;
    assert!(
        text.ends_with("$0.0123 40ms 1 chars, no session log: what is N?"),
        "{text}"
    );
}

#[test]
fn the_finder_gets_its_sign_in_and_nothing_unlisted() {
    const CHILD: &str = "YARD_TEST_FIND_ENV_CHILD";
    // hermetic: set by this test for the child it starts
    if std::env::var_os(CHILD).is_none() {
        let out = crate::testing::command(std::env::current_exe().unwrap())
            .arg("the_finder_gets_its_sign_in_and_nothing_unlisted")
            .env(CHILD, "1")
            .env("MADE_UP_EXTRA_2733", "made-up-value")
            .env("ANTHROPIC_API_KEY", "claude-sign-in")
            .env("YARD_JOB", "7")
            // Not a job's supervisor, so this names nothing to pass on.
            .env("YARD_SET_ENV", "MADE_UP_EXTRA_2733")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        return;
    }
    let dir = Scratch::new().unwrap();
    let program = dir.0.join("claude");
    std::fs::write(
        &program,
        "#!/bin/sh\ncat >/dev/null\nenv >observed\n\
         echo '{\"structured_output\":{\"found\":false,\"answer\":\"\",\"sources\":[]}}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(&program, None, &dir.0, "q").unwrap();
    let seen = std::fs::read_to_string(dir.0.join("observed")).unwrap();
    assert!(
        !seen
            .lines()
            .any(|line| line.starts_with("MADE_UP_EXTRA_2733=")),
        "the finder was given an unlisted name"
    );
    assert!(
        !seen.contains("YARD_JOB="),
        "the finder was given an unlisted name"
    );
    assert!(
        seen.lines()
            .any(|line| line == "ANTHROPIC_API_KEY=claude-sign-in"),
        "the finder was given an unlisted name"
    );
}
