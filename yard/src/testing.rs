//! Helpers the crate's own tests share. The ones that keep a test hermetic,
//! its children, temp dirs and `yard` binary, are in [`hermetic`], which the
//! integration tests include too. The lint that fails on test code going
//! around them is the `yard-lint` workspace member (`lint/`), which
//! `scripts/repo-checks.sh` runs.

#[path = "testing/hermetic.rs"]
mod hermetic;

pub(crate) use hermetic::*;

mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::Path;

    /// The build runs cargo by an absolute path, and cargo gets the settings
    /// the host gave this process for cargo and the toolchain (a linker for a
    /// target, flags) with `PATH`, `HOME` and `RUSTC` as they were at compile
    /// time, so a test that changes `PATH` in the process cannot reach it.
    /// Nothing else of the host's reaches it: not a token, not `TMPDIR`.
    #[test]
    fn the_build_gets_cargo_settings_and_the_pinned_toolchain_and_nothing_else() {
        let host = |names: &[&str]| -> Vec<(OsString, OsString)> {
            names
                .iter()
                .map(|n| (n.into(), format!("host-{n}").into()))
                .collect()
        };
        let env = build_env(host(&[
            "YARD_TOKEN",
            "TMPDIR",
            "GIT_ALLOW_PROTOCOL",
            "SECRET",
            "CARGO_REGISTRIES_CRATES_IO_TOKEN",
            "CARGO_REGISTRY_TOKEN",
            "CARGO_NET_GIT_FETCH_WITH_CLI",
            "CARGO_SOMETHING_ELSE",
            "PATH",
            "RUSTC",
            "CARGO_BUILD_TARGET",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER",
            "RUSTFLAGS",
        ]));
        let names: Vec<&str> = env.iter().map(|(n, _)| n.to_str().unwrap()).collect();
        for name in [
            "YARD_TOKEN",
            "TMPDIR",
            "GIT_ALLOW_PROTOCOL",
            "SECRET",
            "CARGO_REGISTRIES_CRATES_IO_TOKEN",
            "CARGO_REGISTRY_TOKEN",
            "CARGO_NET_GIT_FETCH_WITH_CLI",
            "CARGO_SOMETHING_ELSE",
        ] {
            assert!(!names.contains(&name), "{name} leaked: {names:?}");
        }
        for name in [
            "CARGO_BUILD_TARGET",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER",
            "RUSTFLAGS",
        ] {
            assert!(names.contains(&name), "{name} lost: {names:?}");
        }
        // A pinned name is the compile-time value, or absent: never the host's.
        for name in ["PATH", "RUSTC"] {
            let got = env.iter().find(|(n, _)| n == name).map(|(_, v)| v);
            assert_ne!(got, Some(&OsString::from(format!("host-{name}"))), "{name}");
        }

        let dir = TempDir::new("build-env", "fake-cargo");
        let cargo = dir.join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nenv\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = build_command(cargo.as_os_str(), Path::new("/t/target/debug/yard"));
        assert!(Path::new(command.get_program()).is_absolute());
        let out = command.output().unwrap();
        // Lossy: another test may have left a non-UTF-8 variable in the process.
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if let Some(path) = option_env!("PATH") {
            assert!(text.contains(&format!("\nPATH={path}\n")), "{text}");
        }
        for line in text.lines() {
            let name = line.split_once('=').map_or(line, |(n, _)| n);
            // `PWD`, `SHLVL` and `_` are the shell's own, not the host's.
            let pin = pinned().iter().any(|(pin, _)| *pin == name)
                || ["PWD", "SHLVL", "_"].contains(&name);
            assert!(
                pin || build_env_allows(name),
                "{name} reached the build: {text}"
            );
        }
    }

    /// The root another user's process may pass through is not the private one:
    /// the lane user can enter it but not list it, and cannot enter a test's
    /// private fixtures.
    #[test]
    fn only_the_shared_root_is_open_to_another_user() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(temp_root()), 0o700);
        assert_eq!(mode(shared_root()), 0o711);
        assert_ne!(temp_root(), shared_root());
        let shared = TempDir::shared("share", "dir");
        assert!(shared.starts_with(shared_root()));
        assert!(shared_path("x").starts_with(shared_root()));
    }

    /// Two children get two homes: what one writes under `$HOME`, the next
    /// does not see. They share one `TMPDIR`, this process's [`child_tmp`],
    /// so the macOS git shim reuses its cache there.
    #[test]
    fn a_child_writes_to_a_home_no_other_child_sees_and_shares_one_temp_dir() {
        let run = || {
            let out = command("sh")
                .args([
                    "-c",
                    "ls -A \"$HOME\"; touch \"$HOME/probe\"; echo $HOME; echo $TMPDIR",
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let (first, second) = (run(), run());
        for out in [&first, &second] {
            assert!(!out.contains("probe"), "left by another child: {out}");
        }
        let lines = |out: &str| -> Vec<String> { out.lines().map(String::from).collect() };
        let (first, second) = (lines(&first), lines(&second));
        let n = first.len();
        assert_ne!(
            first[n - 2],
            second[second.len() - 2],
            "one home for two children"
        );
        assert_eq!(first[n - 1], second[second.len() - 1]);
        assert_eq!(Path::new(&first[n - 1]), child_tmp());
        assert!(child_tmp().starts_with(temp_root()));
    }

    /// One-off timing of `git --version` through [`command`]: the macOS shim
    /// took ~59 ms a call with a new `TMPDIR` per child and ~12 ms with the
    /// shared one. It only prints the figure and asserts nothing about the
    /// clock; a host opts in with `YARD_TIME_GIT=1`.
    #[test]
    fn git_through_command_timing() {
        if opt_in("YARD_TIME_GIT").is_none() {
            eprintln!("skipped: set YARD_TIME_GIT=1 to time git through command()");
            return;
        }
        let git = || {
            let status = command("/usr/bin/git").arg("--version").status().unwrap();
            assert!(status.success());
        };
        git();
        let calls = 20;
        let start = std::time::Instant::now();
        for _ in 0..calls {
            git();
        }
        let each = start.elapsed() / calls;
        eprintln!("git --version through command(): {each:?} a call");
    }

    /// The build gets the SQLite flags and incremental setting this crate
    /// was compiled with: with either changed, cargo rebuilds what it covers,
    /// and the next cargo run, with the old value, rebuilds it back.
    #[test]
    fn the_build_keeps_the_settings_cargo_rebuilds_for() {
        let cargo = std::ffi::OsStr::new(env!("CARGO"));
        let command = build_command(cargo, Path::new("/t/target/debug/yard"));
        let get = |name: &str| {
            command
                .get_envs()
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| v)
        };
        let compiled = [
            ("LIBSQLITE3_FLAGS", option_env!("LIBSQLITE3_FLAGS")),
            ("CARGO_INCREMENTAL", option_env!("CARGO_INCREMENTAL")),
        ];
        for (name, value) in compiled {
            assert_eq!(get(name), value.map(std::ffi::OsStr::new), "{name}");
        }
    }

    /// The bundled SQLite is built with memory statistics off, whatever the
    /// environment holds for its flags: with them on, every allocation takes
    /// one process-wide mutex and parallel store opens queue on it. With them
    /// off, `sqlite3_memory_used` reads 0 however much the connection holds.
    #[test]
    fn the_bundled_sqlite_keeps_no_memory_statistics() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE t (x TEXT); INSERT INTO t VALUES (hex(randomblob(100000)));",
        )
        .unwrap();
        // SAFETY: reads a process-wide counter; no pointer is involved.
        assert_eq!(unsafe { rusqlite::ffi::sqlite3_memory_used() }, 0);
    }

    /// The guard's dir is gone once the guard drops, and also when the test
    /// holding it panics.
    #[test]
    fn the_dir_goes_when_the_guard_drops_even_on_panic() {
        let dir = TempDir::new("temp-guard", "drop");
        std::fs::write(dir.join("file"), "x").unwrap();
        let path = dir.to_path_buf();
        assert!(path.is_dir());
        drop(dir);
        assert!(!path.exists());

        let path = std::thread::spawn(|| {
            let dir = TempDir::new("temp-guard", "panic");
            let path = dir.to_path_buf();
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = dir;
                panic!("the test fails");
            }));
            path
        })
        .join()
        .unwrap();
        assert!(!path.exists());
    }

    /// A test that panics with a dir it made read-only still leaves nothing:
    /// the guard gives the dir back its write bit before removing it.
    #[test]
    fn a_dir_left_read_only_by_a_panic_is_still_removed() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::thread::spawn(|| {
            let dir = TempDir::new("temp-guard", "read-only");
            let path = dir.to_path_buf();
            let inner = dir.join("inner");
            std::fs::create_dir_all(inner.join("deep")).unwrap();
            std::fs::write(inner.join("deep/file"), "x").unwrap();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = dir;
                for locked in [inner.join("deep"), inner.clone()] {
                    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o575))
                        .unwrap();
                }
                panic!("the test fails before it restores the modes");
            }));
            path
        })
        .join()
        .unwrap();
        assert!(!path.exists());
    }

    /// A child sees only what [`command`] sets and what its test adds: none
    /// of the host's variables, whatever they are.
    #[test]
    fn a_child_sees_only_the_variables_its_test_sets() {
        let out = command("env")
            .env("YARD_TOKEN", "set-by-test")
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        let mut names: Vec<&str> = text
            .lines()
            .filter_map(|line| line.split_once('=').map(|(name, _)| name))
            .collect();
        names.sort();
        let mut wanted: Vec<&str> = BASE_ENV.iter().copied().chain(["YARD_TOKEN"]).collect();
        wanted.sort();
        assert_eq!(names, wanted);
        assert!(text.contains(&format!("PATH={SYSTEM_PATH}\n")));
        assert!(text.contains("YARD_TOKEN=set-by-test\n"));
        let home = text.lines().find_map(|l| l.strip_prefix("HOME=")).unwrap();
        assert!(Path::new(home).starts_with(temp_root()), "{home}");
    }

    /// A tool off the system's `PATH` runs only when the test names it.
    #[test]
    fn a_tool_runs_only_from_the_path_its_test_names() {
        assert!(command("no-such-tool-anywhere").output().is_err());
        let path = path_with(&["sh"]);
        let out = command("sh")
            .env("PATH", &path)
            .args(["-c", "echo $PATH"])
            .output();
        let out = out.unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            path.to_str().unwrap()
        );
    }

    /// A tool is the first file on the path that can run: a `git` without an
    /// execute bit before the working one does not hide it.
    #[test]
    fn a_tool_without_an_execute_bit_is_not_found() {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new("find-tool", "exec");
        let (dead, live) = (root.join("dead"), root.join("live"));
        for dir in [&dead, &live] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("git"), "#!/bin/sh\n").unwrap();
        }
        let mode = |dir: &Path, mode| {
            std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(mode))
                .unwrap()
        };
        mode(&dead, 0o644);
        mode(&live, 0o755);
        let path = std::env::join_paths([&dead, &live]).unwrap();
        assert_eq!(find_in(&path, "git"), Some(live.join("git")));
        assert_eq!(
            find_in(&std::env::join_paths([&dead]).unwrap(), "git"),
            None
        );
    }

    /// The build gets the cargo settings the tests were compiled under, not the
    /// host's live ones: a variable set in the process later never reaches it.
    #[test]
    fn the_build_takes_no_setting_the_host_changed_after_compiling() {
        let name = "CARGO_BUILD_YARD_LIVE_PROBE";
        assert!(build_env_allows(name));
        // SAFETY: a name no other test or program reads.
        unsafe { std::env::set_var(name, "--live") };
        let command = build_command(
            std::ffi::OsStr::new(env!("CARGO")),
            Path::new("/t/target/debug/yard"),
        );
        let reached = command.get_envs().any(|(n, _)| n == name);
        unsafe { std::env::remove_var(name) };
        assert!(!reached, "{name} reached the build");
        for (name, _) in compiled_host() {
            let name = name.to_str().unwrap();
            let pin = pinned().iter().any(|(pin, _)| *pin == name);
            assert!(pin || build_env_allows(name), "{name}");
        }
    }

    /// Scratch paths sit under one short root per process, short enough for a
    /// socket a few dirs down to fit the 104 bytes macOS allows, and two tests
    /// with one name get two paths.
    #[test]
    fn scratch_paths_are_short_and_apart() {
        let root = temp_root();
        assert!(root.starts_with("/tmp"), "{}", root.display());
        let long = "a-name-much-longer-than-any-test-would-ever-want-to-pick";
        let one = TempDir::new("prefix", long);
        let two = TempDir::new("prefix", long);
        assert_ne!(one.path(), two.path());
        assert!(one.starts_with(root) && two.starts_with(root));
        let socket = one.join("worker/state/runner.sock");
        assert!(
            socket.as_os_str().len() < 104,
            "{} is too long for a socket",
            socket.display()
        );
        assert!(temp_path(long).starts_with(root));
    }

    /// A child test process takes the binary its parent handed it, and nothing
    /// a host set: a bare path, a stale one or another process's is ignored.
    #[test]
    fn a_handed_binary_is_trusted_only_from_the_parent_that_handed_it() {
        let me = std::process::id();
        let value = handed("/some/target/debug/yard");
        assert_eq!(
            handed_by(&value, me),
            Some(std::path::PathBuf::from("/some/target/debug/yard"))
        );
        assert_eq!(handed_by(&value, me + 1), None);
        assert_eq!(handed_by(std::ffi::OsStr::new("/stale/yard"), me), None);
        assert_eq!(handed_by(std::ffi::OsStr::new(""), me), None);
    }

    /// The `yard` binary is there and runs, whatever way the tests were built.
    #[test]
    fn the_yard_binary_runs() {
        let out = command(yard_binary()).arg("--help").output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    /// Lay out a target root, optionally with a triple dir, and a fake cargo
    /// that makes the `yard` the arguments ask for; the absent-binary branch
    /// then yields a supervisor that runs, whatever the layout.
    fn fallback_makes_a_runnable_yard(triple: Option<&str>) {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new("yard-bin", "fallback");
        std::fs::write(root.join("CACHEDIR.TAG"), "").unwrap();
        let mut profile = root.to_path_buf();
        if let Some(t) = triple {
            profile.push(t);
        }
        profile.push("debug");
        std::fs::create_dir_all(profile.join("deps")).unwrap();
        let yard = profile.join("yard");
        assert!(!yard.exists());
        // Places the stub where cargo would: <target-dir>[/<triple>]/debug/yard.
        let cargo = root.join("cargo");
        std::fs::write(
            &cargo,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in\n\
             --target-dir) d=$2; shift;; --target) t=/$2; shift;; esac; shift; done\n\
             mkdir -p \"$d$t/debug\" && printf '#!/bin/sh\\nexit 0\\n' > \"$d$t/debug/yard\" \
             && chmod +x \"$d$t/debug/yard\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        build_yard_with(cargo.as_os_str(), &yard);
        assert!(command(&yard).status().unwrap().success());
    }

    /// A `yard` that exists but is stale is built again, not reused.
    #[test]
    fn an_existing_stale_yard_binary_is_rebuilt() {
        let root = TempDir::new("yard-bin", "stale");
        std::fs::write(root.join("CACHEDIR.TAG"), "").unwrap();
        let profile = root.join("debug");
        std::fs::create_dir_all(&profile).unwrap();
        let yard = profile.join("yard");
        std::fs::write(&yard, "stale").unwrap();
        let cargo = root.join("cargo");
        std::fs::write(
            &cargo,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in --target-dir) d=$2; shift;; esac; shift; done\n\
             printf fresh > \"$d/debug/yard\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        build_yard_with(cargo.as_os_str(), &yard);
        assert_eq!(std::fs::read_to_string(&yard).unwrap(), "fresh");
    }

    #[test]
    fn a_missing_yard_binary_is_built_where_it_is_wanted() {
        fallback_makes_a_runnable_yard(None);
    }

    #[test]
    fn a_missing_yard_binary_is_built_under_the_build_target_triple() {
        fallback_makes_a_runnable_yard(Some("x86_64-unknown-linux-gnu"));
    }
}

/// The one wait every test shares; see the file.
#[path = "test_wait.rs"]
pub(crate) mod wait;
