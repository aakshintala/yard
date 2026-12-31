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

/// Names the directory of the fixtures, to the child process the test below
/// runs in.
const CHILD: &str = "YARD_TEST_CLONE_DIR";
const TOKEN: &str = "ghs_one_call_read_only";
const WRONG: &str = "ghs_one_call_not_taken";

fn script(path: &std::path::Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Appends the arguments of the script and of each of its ancestors to `log`.
fn records_processes(log: &std::path::Path) -> String {
    format!(
        "p=$$\nwhile [ \"$p\" -gt 1 ]; do ps -o args= -p \"$p\" >>{log:?}; \
         case \"$(ps -o args= -p \"$p\")\" in *--nocapture*) break;; esac; \\
         p=$(ps -o ppid= -p \"$p\" | tr -d ' '); done"
    )
}

/// A new clone through the worker and runner, from an origin that serves only
/// who has the call's token from the credential helper. It runs in a process
/// of its own, whose `PATH` leads to a `git` that traces every git process and
/// takes GitHub's address to that origin, and whose output is the worker's
/// log: no argument list, log or file holds a token.
#[test]
fn a_new_clone_gets_the_one_call_token_and_nothing_shows_it() {
    // hermetic: the variable this test set for its child.
    if let Some(dir) = std::env::var_os(CHILD) {
        return clone_in_child(std::path::Path::new(&dir));
    }
    let dir = crate::testing::temp_path("worker-clones-token");
    let _ = fs::remove_dir_all(&dir);
    crate::testing::remove_at_exit(&dir);
    // The fixtures name the tokens, so they are apart from what is searched.
    let fixtures = dir.join("fixtures");
    let run = dir.join("run");
    let bin = fixtures.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&run).unwrap();
    let git = |args: &[&str]| {
        let ran = crate::testing::command("git")
            .args(args)
            .current_dir(&fixtures)
            .status()
            .unwrap();
        assert!(ran.success(), "{args:?}");
    };
    git(&["init", "--quiet", "work"]);
    git(&[
        "-C",
        "work",
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "one",
    ]);
    for name in ["gadgets", "refused"] {
        git(&[
            "clone",
            "--quiet",
            "--bare",
            "work",
            &format!("origin/{name}.git"),
        ]);
    }
    let processes = run.join("processes.log");
    let records = records_processes(&processes);
    script(
        &fixtures.join("yard"),
        &format!(
            "{records}\n\
             if [ \"$1\" = gh-token ]; then\n\
             case \"$*\" in *example/refused*) echo {WRONG};; *) echo {TOKEN};; esac\n\
             exit\nfi\n\
             cat >/dev/null\n\
             case \"$*\" in *get) printf 'username=x-access-token\\npassword=%s\\n' \"$YARD_GIT_TOKEN\";; esac"
        ),
    );
    let upload = fixtures.join("upload-pack");
    script(
        &upload,
        &format!(
            "{records}\n\
             got=$(printf 'protocol=https\\nhost=github.com\\npath=example/x.git\\n\\n' |\n\
             git credential fill | sed -n 's/^password=//p')\n\
             [ \"$got\" = {TOKEN} ] || {{ echo 'the origin refused' >&2; exit 1; }}\n\
             exec git-upload-pack \"$@\""
        ),
    );
    let path = crate::testing::path_with(&["git", "sh"]);
    let real = std::env::split_paths(&path)
        .map(|entry| entry.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    script(
        &bin.join("git"),
        &format!(
            "GIT_TRACE={trace:?}\nexport GIT_TRACE\n\
             n=$#\nfor a in \"$@\"; do set -- \"$@\" \"$a\"\n\
             if [ \"$a\" = clone ]; then set -- \"$@\" '--upload-pack={upload}'; fi\ndone\nshift $n\n\
             exec {real:?} -c 'url.file://{origin}/.insteadOf=https://github.com/example/' \"$@\"",
            trace = run.join("git-trace.log"),
            origin = fixtures.join("origin").display(),
            upload = upload.display(),
        ),
    );
    let path = std::env::join_paths([bin].into_iter().chain(std::env::split_paths(&path))).unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let test = format!("{module}::a_new_clone_gets_the_one_call_token_and_nothing_shows_it");
    let out = crate::testing::command(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--test-threads=1", "--nocapture"])
        .env(CHILD, &dir)
        // Or the child's `worker_config` would build `yard` with cargo.
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(crate::testing::yard_binary()),
        )
        .env("PATH", path)
        .output()
        .unwrap();
    let logs = [out.stdout, out.stderr].concat();
    let logs = String::from_utf8_lossy(&logs);
    assert!(
        out.status.success() && logs.contains("test result: ok. 1 passed"),
        "{logs}"
    );
    let processes = fs::read_to_string(&processes).unwrap();
    let trace = fs::read_to_string(run.join("git-trace.log")).unwrap();
    // The credential path ran, and was observed.
    assert!(processes.contains("credential get"), "{processes}");
    assert!(processes.contains(" clone --"), "{processes}");
    assert!(trace.contains("upload-pack"), "{trace}");
    for token in [TOKEN, WRONG] {
        assert!(!logs.contains(token), "{logs}");
        let mut stack = vec![run.clone()];
        while let Some(path) = stack.pop() {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            } else if meta.is_file() {
                let bytes = fs::read(&path).unwrap();
                let held = bytes.windows(token.len()).any(|w| w == token.as_bytes());
                assert!(!held, "{}", path.display());
            }
        }
    }
}

fn clone_in_child(dir: &std::path::Path) {
    let run = dir.join("run");
    let yard = dir.join("fixtures/yard");
    let (_worker, _listener, mut yardd, _thread) =
        connected_with(&run, 7200, |worker| worker.config.yard = yard);
    let clone = |id, name: &str| Message::CloneRepo {
        id,
        repo: format!("example/{name}"),
        github_token: None,
    };
    // The host had no clone, so the first report naming one is the clone's.
    yardd.send(&clone(1, "gadgets"));
    let repos = yardd.until("the new clone reported", |line| match line {
        Message::Capacity { repos, .. } if !repos.is_empty() => Some(repos),
        Message::Error { error, .. } => panic!("{error:?}"),
        _ => None,
    });
    assert_eq!(repos, ["example/gadgets"]);
    assert!(
        run.join("worker/clones/example/gadgets/.git/config")
            .is_file()
    );
    let Message::Error { error, .. } = yardd.call(clone(2, "refused"), 2) else {
        panic!("a clone with a token the origin does not take was made");
    };
    let error = format!("{error:?}");
    assert!(error.contains("the origin refused"), "{error}");
    // What `yardd` would log of it.
    eprintln!("{error}");
}
