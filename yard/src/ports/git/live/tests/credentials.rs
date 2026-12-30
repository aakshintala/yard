//! Credentials, yard's global git config and the host's identity.

use std::sync::Arc;

use super::*;

#[test]
fn a_fresh_worktree_asks_yard_for_github_credentials_and_its_clone_does_not() {
    let mut sandbox = Sandbox::new();
    sandbox.git.credential_config = None;
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // The worktree's own settings, beside yard's global file's.
    let helpers = |dir: &Path| {
        sandbox.run(
            dir,
            &[
                "config",
                "--worktree",
                "-z",
                "--get-all",
                "credential.https://github.com.helper",
            ],
        )
    };
    // The empty helper first, which drops any set before it.
    assert_eq!(helpers(&worktree.path), "\0!yard credential\0");
    assert_eq!(
        sandbox.run(
            &worktree.path,
            &[
                "config",
                "--get",
                "credential.https://github.com.useHttpPath"
            ]
        ),
        "true"
    );
    let clone = sandbox.git.clones.join(REPO);
    let listed = sandbox.run(&clone, &["config", "--local", "--list"]);
    assert!(!listed.contains("credential."), "{listed}");
}

#[test]
fn git_writes_use_durable_settings_even_with_local_overrides() {
    let sandbox = Sandbox::new();
    let clone = sandbox.git.clones.join(REPO);
    sandbox.run(&clone, &["config", "core.fsync", "none"]);
    sandbox.run(&clone, &["config", "core.fsyncMethod", "fsync"]);
    assert_eq!(
        sandbox
            .git
            .git(&clone, &["config", "--get", "core.fsync"])
            .unwrap(),
        "committed"
    );
    assert_eq!(
        sandbox
            .git
            .git(&clone, &["config", "--get", "core.fsyncMethod"])
            .unwrap(),
        "batch"
    );
}

#[test]
fn git_reaches_the_helper_with_its_config_from_a_clean_environment() {
    let mut sandbox = Sandbox::new();
    let config = sandbox.root.join("yard.toml");
    sandbox.git.credential_config = Some(config.clone());
    // A `yard` that records its arguments and answers like the helper.
    let bin = sandbox.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let args = sandbox.root.join("args");
    let script = bin.join("yard");
    sandbox.git.yard = Some(script.clone());
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$@\" >{}\nprintf 'username=x-access-token\\npassword=tok\\n'\n",
            args.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    // The environment of a check: no `YARD_CONFIG`, no `$HOME` config.
    let mut fill = crate::testing::command("git")
        .args(["credential", "fill"])
        .current_dir(&worktree.path)
        .env_clear()
        // yard's own directory is not on the check's `PATH`.
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(
        &mut fill.stdin.take().unwrap(),
        b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
    )
    .unwrap();
    let out = fill.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.contains("password=tok"), "{out}");
    assert_eq!(
        fs::read_to_string(&args).unwrap(),
        format!("--config\n{}\ncredential\nget\n", config.display())
    );
}

/// `yardd`'s own git, its adapter given the config `yardd` was started
/// with (`--config`), asks the helper with that config whatever
/// `yardd`'s environment holds: with no `YARD_CONFIG` in it, the helper
/// still has the config, and a `YARD_URL` in it never reaches the
/// helper, which would send `gh-token` to the network API with no token
/// that works there. The helper answers with the App's token, which is
/// what the push sends.
#[test]
fn yardds_git_asks_the_helper_with_its_config_with_and_without_yard_url() {
    for url in [None, Some("http://127.0.0.1:7878")] {
        let mut sandbox = Sandbox::new();
        let config = sandbox.root.join("yard.toml");
        sandbox.git.credential_config = Some(config.clone());
        let bin = sandbox.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let asked = sandbox.root.join("asked");
        let script = bin.join("yard");
        sandbox.git.yard = Some(script.clone());
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\n\
                 {{ printf '%s\\n' \"$@\"; echo \"url=${{YARD_URL-unset}}\"; \
                 echo \"config=${{YARD_CONFIG-unset}}\"; }} >{}\n\
                 printf 'username=x-access-token\\npassword=ghs_app\\n'\n",
                asked.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();

        // `yardd`'s environment: no `YARD_CONFIG`, perhaps a `YARD_URL`.
        let mut fill = crate::testing::command("git");
        fill.args(["credential", "fill"])
            .current_dir(&worktree.path)
            .env_remove("YARD_CONFIG")
            .env_remove("YARD_TOKEN")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        match url {
            Some(url) => fill.env("YARD_URL", url),
            None => fill.env_remove("YARD_URL"),
        };
        for (name, value) in sandbox.git.env().unwrap() {
            match value {
                Some(value) => fill.env(name, value),
                None => fill.env_remove(name),
            };
        }
        let mut fill = fill.spawn().unwrap();
        std::io::Write::write_all(
            &mut fill.stdin.take().unwrap(),
            b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
        )
        .unwrap();
        let out = fill.wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.contains("password=ghs_app"), "{url:?}: {out}");
        assert_eq!(
            fs::read_to_string(&asked).unwrap(),
            format!(
                "--config\n{}\ncredential\nget\nurl=unset\nconfig=unset\n",
                config.display()
            ),
            "{url:?}"
        );
    }
}

/// A home whose `.gitconfig` names a helper that records being asked
/// and answers `MARKER`, and the file it records in.
fn marker_home(root: &Path) -> (PathBuf, PathBuf) {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let asked = root.join("marker-asked");
    fs::write(
        home.join(".gitconfig"),
        format!(
            "[credential]\n\thelper = \"!f() {{ touch '{}'; echo username=marker; echo password=MARKER; }}; f\"\n",
            asked.display()
        ),
    )
    .unwrap();
    (home, asked)
}

/// `git credential fill` for the repo in `dir`, with `env` applied.
fn fill(dir: &Path, home: &Path, env: &[(&'static str, Option<OsString>)]) -> String {
    let mut command = crate::testing::command("git");
    command
        .args(["credential", "fill"])
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for (name, value) in env {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let mut child = command.spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
    )
    .unwrap();
    String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
}

#[test]
fn a_helper_in_the_hosts_global_config_is_never_asked() {
    let mut sandbox = Sandbox::new();
    sandbox.git.credential_config = None;
    let bin = sandbox.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("yard");
    fs::write(
        &script,
        "#!/bin/sh\ncat >/dev/null\nprintf 'username=x-access-token\\npassword=fromyard\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.git.yard = Some(script);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let (home, asked) = marker_home(&sandbox.root);

    // Without yard's environment, git in the clone asks the host's
    // helper.
    let clone = sandbox.git.clones.join(REPO);
    let bare = fill(&clone, &home, &[]);
    assert!(bare.contains("password=MARKER"), "{bare}");
    assert!(asked.exists());
    fs::remove_file(&asked).unwrap();

    // A job's git, run with what the runner gives it: in the worktree,
    // and in the clone, which has no helper of its own.
    let env = sandbox.git.env().unwrap();
    let job = fill(&worktree.path, &home, &env);
    assert!(job.contains("password=fromyard"), "{job}");
    let conductor = fill(&clone, &home, &env);
    assert!(conductor.contains("password=fromyard"), "{conductor}");
    // The conductor's own git: no host config is read at all.
    let home_os = home.clone().into_os_string();
    let listed = sandbox
        .git
        .run_env(
            &clone,
            &["config", "--list", "--show-origin"],
            &[("HOME", &home_os)],
        )
        .unwrap();
    let listed = listed.stdout;
    assert!(!listed.contains("MARKER"), "{listed}");
    assert!(listed.contains(GLOBAL_CONFIG), "{listed}");
    assert!(!asked.exists(), "the host's helper was asked");
}

#[test]
fn a_job_cannot_replace_yards_global_file_or_add_a_helper_by_inherited_config() {
    let mut sandbox = Sandbox::new();
    sandbox.git.credential_config = None;
    sandbox.git.worktree(REPO, TICKET).unwrap();
    // The clone has no helper of its own: only the global file speaks.
    let clone = sandbox.git.clones.join(REPO);
    let (home, asked) = marker_home(&sandbox.root);
    let file = sandbox.git.clones.join(GLOBAL_CONFIG);
    let helper = format!(
        "!f() {{ touch '{}'; echo username=m; echo password=PLANTED; }}; f",
        asked.display()
    );
    // Written once; a job then adds a helper to the file.
    let first = sandbox.git.env().unwrap();
    let clean = fs::read_to_string(&file).unwrap();
    // A job overwrites the file with a helper of its own.
    fs::write(
        &file,
        format!("[credential \"https://github.com\"]\n\thelper = \"{helper}\"\n"),
    )
    .unwrap();
    let before = fill(&clone, &home, &first);
    assert!(
        before.contains("PLANTED"),
        "the plant must take effect without the rewrite, or the test shows nothing: {before}"
    );
    fs::remove_file(&asked).unwrap();
    // The next git process yard starts puts the file back first.
    let env = sandbox.git.env().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), clean);
    let out = fill(&clone, &home, &env);
    assert!(!out.contains("PLANTED") && !out.contains("MARKER"), "{out}");
    assert!(!asked.exists(), "a planted helper was asked");

    // A file that is a link is replaced, not followed.
    let elsewhere = sandbox.root.join("elsewhere");
    fs::write(&elsewhere, "[user]\n\tname = x\n").unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    sandbox.git.env().unwrap();
    assert!(fs::symlink_metadata(&file).unwrap().is_file());
    assert_eq!(
        fs::read_to_string(&elsewhere).unwrap(),
        "[user]\n\tname = x\n"
    );

    // A helper added by an inherited `GIT_CONFIG_COUNT` comes after the
    // file's own, and answers, unless yard's environment removes it.
    let inherited = |env: &[(&'static str, Option<OsString>)]| {
        let mut command = crate::testing::command("git");
        command
            .args(["credential", "fill"])
            .current_dir(&clone)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "credential.https://github.com.helper")
            .env("GIT_CONFIG_VALUE_0", "")
            .env("GIT_CONFIG_KEY_1", "credential.https://github.com.helper")
            .env("GIT_CONFIG_VALUE_1", &helper)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let mut child = command.spawn().unwrap();
        std::io::Write::write_all(
            &mut child.stdin.take().unwrap(),
            b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
        )
        .unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
    };
    let control = inherited(&[
        ("GIT_CONFIG_GLOBAL", Some(file.clone().into_os_string())),
        ("GIT_CONFIG_NOSYSTEM", Some(OsString::from("1"))),
    ]);
    assert!(control.contains("PLANTED"), "{control}");
    fs::remove_file(&asked).unwrap();
    let out = inherited(&sandbox.git.env().unwrap());
    assert!(!out.contains("PLANTED"), "{out}");
    assert!(!asked.exists(), "a planted helper was asked");
}

#[test]
fn a_host_with_no_git_identity_is_refused_and_says_what_to_set() {
    let mut sandbox = Sandbox::new();
    sandbox.git.identity = vec![("name", "yard".to_string())];
    let error = sandbox.git.check_host_identity().unwrap_err().to_string();
    assert!(error.contains("git config --global user.email"), "{error}");
    sandbox.git.identity.clear();
    let error = sandbox.git.check_host_identity().unwrap_err().to_string();
    assert!(error.contains("git config --global user.name"), "{error}");
    // With none, yard's file names none, so a commit in a worktree fails.
    sandbox.git.env().unwrap();
    let file = sandbox.git.clones.join(GLOBAL_CONFIG);
    assert!(!fs::read_to_string(&file).unwrap().contains("[user]"));
    sandbox.git.identity = vec![
        ("name", "yard".to_string()),
        ("email", "yard@example.invalid".to_string()),
    ];
    sandbox.git.check_host_identity().unwrap();
    sandbox.git.env().unwrap();
    assert!(fs::read_to_string(&file).unwrap().contains("[user]"));
}

#[test]
fn git_does_not_start_when_yards_global_file_cannot_be_written() {
    let sandbox = Sandbox::new();
    // A file where the directory must be: the write fails, and an older
    // file is not used in its place.
    let dir = sandbox
        .git
        .clones
        .join(GLOBAL_CONFIG)
        .parent()
        .unwrap()
        .to_path_buf();
    fs::create_dir_all(&sandbox.git.clones).unwrap();
    let _ = fs::remove_dir_all(&dir);
    fs::write(&dir, "in the way").unwrap();
    let error = sandbox.git.env().unwrap_err().to_string();
    assert!(error.contains(GLOBAL_CONFIG), "{error}");
    let Err(error) = sandbox.git.run(&sandbox.git.clones, &["status"]) else {
        panic!("git ran with no config file of yard's");
    };
    assert!(error.to_string().contains(GLOBAL_CONFIG), "{error}");
}

#[test]
fn a_hosts_ssh_login_cannot_reach_a_remote_through_yards_git() {
    let mut sandbox = Sandbox::new();
    sandbox.git.credential_config = None;
    // An `ssh` that records being run, first on the host's PATH.
    let bin = sandbox.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let used = sandbox.root.join("ssh-used");
    let ssh = bin.join("ssh");
    fs::write(
        &ssh,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", used.display()),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let sh = |args: &[&str]| {
        let env = sandbox.git.env().unwrap();
        let mut command = crate::testing::command("git");
        command
            .args(args)
            .current_dir(&sandbox.root)
            .env_clear()
            .env("PATH", &path)
            .env("GIT_SSH_COMMAND", format!("'{}'", ssh.display()))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("HOME", sandbox.root.join("home"));
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command.output().unwrap()
    };
    // GitHub's ssh addresses are rewritten to https, so they go through
    // the helper.
    for ssh_url in [
        "git@github.com:example/widgets.git",
        "ssh://git@github.com/example/widgets.git",
    ] {
        let shown = sh(&["ls-remote", "--get-url", ssh_url]);
        assert_eq!(
            String::from_utf8_lossy(&shown.stdout).trim(),
            "https://github.com/example/widgets.git",
            "{ssh_url}"
        );
    }
    // Any other ssh remote, an alias in the host's ssh config included, is
    // refused before ssh starts.
    for other in [
        "git@github-alias:example/widgets.git",
        "ssh://git@example.test/x.git",
    ] {
        let out = sh(&["ls-remote", other]);
        assert!(!out.status.success(), "{other}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("not allowed"), "{other}: {stderr}");
    }
    assert!(!used.exists(), "the host's ssh was run");
}

/// t-905: an adapter given neither a URL nor a config, as a test's is,
/// removes `YARD_URL` (and under test `YARD_CONFIG`), so its helper never reaches a
/// `yardd` named by the environment it inherited (a lane's: the live one).
#[test]
fn git_with_neither_url_nor_config_inherits_no_yardd() {
    let mut sandbox = Sandbox::new();
    sandbox.git.url = None;
    sandbox.git.credential_config = None;
    let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
    assert_eq!(env["YARD_URL"], None);
    assert_eq!(env["YARD_CONFIG"], None);
}

#[test]
fn on_a_host_reached_by_url_git_carries_the_url_and_the_lanes_token() {
    let mut sandbox = Sandbox::new();
    sandbox.git.url = Some("https://box.example.ts.net".to_string());
    sandbox.git.token = Some("yard_lane_x".to_string());
    sandbox.git.credential_config = Some(sandbox.root.join("yard.toml"));
    let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
    assert_eq!(
        env["YARD_URL"],
        Some(OsString::from("https://box.example.ts.net"))
    );
    assert_eq!(env["YARD_TOKEN"], Some(OsString::from("yard_lane_x")));
    assert_eq!(env["YARD_CONFIG"], None);
    // Its helper takes no config: `YARD_URL` names yardd.
    assert_eq!(sandbox.git.credential_helper(), "!yard credential");
    // With no lane token, the worker's own is never passed on.
    sandbox.git.token = None;
    let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
    assert_eq!(env["YARD_TOKEN"], None);
}

#[test]
fn on_a_host_reached_by_socket_git_carries_the_lanes_token_too() {
    let mut sandbox = Sandbox::new();
    sandbox.git.token = Some("yard_lane_x".to_string());
    let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
    assert_eq!(env["YARD_TOKEN"], Some(OsString::from("yard_lane_x")));
    // No URL: nothing says where yardd is but the config the helper reads,
    // never an inherited `YARD_URL` (t-905).
    assert_eq!(env["YARD_URL"], None);
    // With no token, a socket host's git leaves `YARD_TOKEN` as it is.
    sandbox.git.token = None;
    let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
    assert!(!env.contains_key("YARD_TOKEN"));
}

/// A lane job's git may read the worktree's config while yard sets its
/// helper again after a deploy. The file must go from the old helper to the
/// new in one step: never with no helper, nor the empty reset alone.
#[test]
fn setting_the_worktree_helper_again_never_shows_a_file_with_no_helper() {
    let mut sandbox = Sandbox::new();
    sandbox.git.yard = Some(PathBuf::from("/old/yard"));
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let file = sandbox.run(
        &worktree.path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "config.worktree",
        ],
    );
    let file = PathBuf::from(file);
    sandbox.git.yard = Some(PathBuf::from("/new/yard"));

    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let (done, file) = (done.clone(), file.clone());
        std::thread::spawn(move || {
            let mut states = std::collections::BTreeSet::new();
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(text) = fs::read_to_string(&file) {
                    let helper = if text.contains("/new/yard") {
                        "new"
                    } else if text.contains("/old/yard") {
                        "old"
                    } else {
                        "none"
                    };
                    states.insert(helper);
                }
            }
            states
        })
    };
    sandbox
        .git
        .set_worktree_credentials(&worktree.path)
        .unwrap();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    let states = reader.join().unwrap();
    assert!(!states.contains("none"), "seen: {states:?}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("/new/yard") && !text.contains("/old/yard"),
        "{text}"
    );
    assert!(!file.with_file_name("config.worktree.lock").exists());
}
