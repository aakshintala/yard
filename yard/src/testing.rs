//! Helpers the crate's own tests share. The ones that keep a test hermetic,
//! its children, temp dirs and `yard` binary, are in [`hermetic`], which the
//! integration tests include too. The tests here fail on test code that goes
//! around them.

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

    /// `scripts/hermetic.sh`, the hermetic lint, run over the workspace at
    /// `root`: whether it passed, and what it printed. Its header has the
    /// rule; this file keeps no scanner of its own.
    fn lint(root: &Path) -> (bool, String) {
        let out = command("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/hermetic.sh"))
            .arg(root)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            matches!(out.status.code(), Some(0 | 1)),
            "hermetic.sh did not run: {out:?}"
        );
        (out.status.success(), stdout)
    }

    /// A scratch workspace of one package holding `files`, each a path from
    /// the workspace and its text.
    fn workspace(name: &str, files: &[(&str, &str)]) -> TempDir {
        let root = TempDir::new("hermetic-lint", name);
        let files = [("Cargo.toml", "[workspace]\nmembers = [\".\"]\n")]
            .iter()
            .chain(files);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        root
    }

    /// A workspace whose manifest lists its members with single quotes, a
    /// valid TOML string, is still scanned: its test file's break is flagged.
    #[test]
    fn the_lint_reads_single_quoted_workspace_members() {
        let root = workspace(
            "single-quoted",
            &[
                ("Cargo.toml", "[workspace]\nmembers = ['.']\n"),
                (
                    "tests/t.rs",
                    "fn t() { let _ = std::process::Command::new(\"x\"); }\n",
                ),
            ],
        );
        let (passed, stdout) = lint(&root);
        assert!(!passed, "{stdout}");
        assert!(!breaks(&stdout, "tests/t.rs").is_empty(), "{stdout}");
    }

    /// The breaks the lint printed for `file`, as `(line from 0, what)`.
    fn breaks(stdout: &str, file: &str) -> Vec<(usize, String)> {
        stdout
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix(file)?.strip_prefix(':')?;
                let (n, what) = rest.split_once(": ")?;
                Some((n.parse::<usize>().ok()? - 1, what.to_string()))
            })
            .collect()
    }

    /// The lint on one source file: under `tests/`, where it is test code
    /// whole, or else as `src/lib.rs`, where test code is what sits under a
    /// test attribute.
    fn scan(text: &str, whole: bool) -> Vec<(usize, String)> {
        let file = if whole { "tests/t.rs" } else { "src/lib.rs" };
        let root = workspace("scan", &[(file, text)]);
        let (passed, stdout) = lint(&root);
        let found = breaks(&stdout, file);
        assert_eq!(passed, found.is_empty(), "{stdout}");
        found
    }

    /// No test code starts a child, makes a temp dir or reads the host's
    /// environment except through the helpers in `testing/hermetic.rs`: a test
    /// that does would pass here and fail on a host whose environment differs.
    /// Every package of the workspace is checked, not this one alone. The lane
    /// check and PR CI run the same script, with no build.
    #[test]
    fn test_code_reaches_the_host_only_through_the_helpers() {
        let (passed, stdout) = lint(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert!(passed, "test code goes around the helpers:\n{stdout}");
    }

    /// A test file that makes a path under `std::env::temp_dir()`, and one
    /// that starts a child with `Command::new`, each fail the lint with a line
    /// naming the file, the line and what to do instead.
    #[test]
    fn the_lint_flags_a_temp_dir_and_a_command_new_in_a_test_file() {
        let root = workspace(
            "flags",
            &[
                (
                    "tests/temp.rs",
                    "#[test]\nfn t() {\n    let dir = std::env::temp_dir();\n}\n",
                ),
                (
                    "tests/child.rs",
                    "use std::process::Command;\n#[test]\nfn t() {\n    Command::new(\"git\");\n}\n",
                ),
            ],
        );
        let (passed, stdout) = lint(&root);
        assert!(!passed, "{stdout}");
        assert!(
            stdout.contains("tests/temp.rs:3: `temp_dir()`: make scratch paths with testing::TempDir or testing::temp_path"),
            "{stdout}"
        );
        assert!(
            stdout
                .contains("tests/child.rs:4: `Command::new`: start a child with testing::command"),
            "{stdout}"
        );
    }

    /// `hermetic.rs` and `build_env_allow.rs`, the one place test code reads
    /// the host, pass; the same text anywhere else in test code does not.
    #[test]
    fn the_lint_passes_hermetic_rs_itself() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testing");
        let hermetic = std::fs::read_to_string(src.join("hermetic.rs")).unwrap();
        let allow = std::fs::read_to_string(src.join("build_env_allow.rs")).unwrap();
        let root = workspace(
            "allowed",
            &[
                ("src/lib.rs", "#[cfg(test)]\nmod testing;\n"),
                (
                    "src/testing.rs",
                    "#[path = \"testing/hermetic.rs\"]\nmod hermetic;\nmod copy;\n",
                ),
                ("src/testing/hermetic.rs", &hermetic),
                ("src/testing/build_env_allow.rs", &allow),
                ("src/testing/copy.rs", &hermetic),
            ],
        );
        let (passed, stdout) = lint(&root);
        assert!(!passed, "{stdout}");
        assert!(
            breaks(&stdout, "src/testing/hermetic.rs").is_empty(),
            "{stdout}"
        );
        assert!(
            breaks(&stdout, "src/testing/build_env_allow.rs").is_empty(),
            "{stdout}"
        );
        assert!(
            !breaks(&stdout, "src/testing/copy.rs").is_empty(),
            "{stdout}"
        );
    }

    /// The lint finds what it looks for in test code, skips prod code, string
    /// literals and comments, and lets a `hermetic:` line through.
    #[test]
    fn the_lint_sees_test_code_only() {
        let source = concat!(
            "fn prod() { std::process::Command::new(\"git\"); }\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    fn a() { let s = \"Command::new(\"; } // Command::new(\n",
            "    fn b() { let c = '{'; std::env::temp_dir(); }\n",
            "    // hermetic: set by the test above\n",
            "    fn c() { std::env::var(\"X\"); }\n",
            "}\n",
            "fn after() { std::env::temp_dir(); }\n",
        );
        let lines: Vec<usize> = scan(source, false)
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(lines, [4, 4], "temp_dir, twice over");
    }

    /// A test under a `cfg` spelled with extra whitespace is test code: a host
    /// read in it is seen.
    #[test]
    fn the_lint_sees_spaced_cfg_attributes() {
        let sources = [
            "#[cfg( test )]\nmod m { fn t() { std::env::var(\"YARD_TOKEN\"); } }\n",
            "#[cfg ( all ( test , unix ) )]\nmod m { fn t() { std::env::var(\"X\"); } }\n",
            "#[\ncfg(test)]\nmod m { fn t() { std::env::var(\"X\"); } }\n",
        ];
        for source in sources {
            assert!(!scan(source, false).is_empty(), "not seen: {source}");
        }
        let prod =
            "fn prod() { std::env::var(\"X\"); }\n#[cfg(test)]\nmod m { #[test]\nfn t() {} }\n";
        assert!(scan(prod, false).is_empty());
    }

    /// A `#[test]` outside a `#[cfg(test)]` module is a violation, and a host
    /// read in it, or in the helper beside it that it calls, is not missed.
    #[test]
    fn the_lint_refuses_a_test_outside_a_test_module() {
        let sources = [
            "fn prod() {}\n#[test]\nfn t() { std::env::var(\"YARD_TOKEN\"); }\n",
            "#[ test ]\nfn t() { helper(); }\nfn helper() { std::env::var(\"YARD_TOKEN\"); }\n",
            "#[tokio::test]\nasync fn t() { helper(); }\nfn helper() { std::env::var_os(\"X\"); }\n",
            "#[test]\nfn t() {}\n",
            "#[cfg(test)]\n#[test]\nfn standalone() {}\n",
            "#[cfg(test)]\nfn helper() {}\n#[test]\nfn standalone() {}\n",
        ];
        for source in sources {
            let found = scan(source, false);
            assert!(
                found
                    .iter()
                    .any(|(_, what)| what.contains("outside a #[cfg(test)]")),
                "not seen: {source}"
            );
        }
        // Whole in a test file, the same helper is checked as test code.
        let helper = "#[test]\nfn t() { helper(); }\nfn helper() { std::env::var(\"X\"); }\n";
        assert!(!scan(helper, true).is_empty());
    }

    /// A test-only import is test code: a host read through it is seen, by
    /// the whole check and not by its spelling rules alone.
    #[test]
    fn the_lint_sees_a_host_read_through_a_test_only_import() {
        let sources = [
            "#[cfg(test)] use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn leaks() { super::var(\"YARD_TOKEN\"); } }\n",
            "#[cfg(test)]\nuse std::env::var;\n#[test]\nfn leaks() { var(\"YARD_TOKEN\"); }\n",
            "#[cfg(test)]\nuse std::env::{self, vars};\nfn prod() {}\n",
            "#[cfg(test)]\nuse std::env::*;\nfn prod() {}\n",
        ];
        for source in sources {
            let found = scan(source, false);
            assert!(
                found
                    .iter()
                    .any(|(_, what)| what.contains("reads only variables")),
                "not seen: {source}: {found:?}"
            );
        }
        // An import that is not under a test attribute is production code's.
        let prod = "use std::env::var;\nfn prod() { var(\"X\"); }\n#[cfg(test)]\nmod m {}\n";
        assert!(scan(prod, false).is_empty());
    }

    /// A name production code imports from `std::env` is a host read when a
    /// test calls it, or imports it, through `super`.
    #[test]
    fn the_lint_sees_a_host_read_through_a_production_import() {
        let sources = [
            "use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn t() { super::var(\"YARD_TOKEN\"); } }\n",
            "use std::env::var as read;\n#[cfg(test)]\nmod m { use super::*; #[test] fn t() { read(\"X\"); } }\n",
            "use std::env::{self, vars_os};\n#[cfg(test)]\nmod m { use super::vars_os; }\n",
            "use std::env::*;\n#[cfg(test)]\nmod m { #[test] fn t() { super::temp_dir(); } }\n",
        ];
        for source in sources {
            let found = scan(source, false);
            assert!(!found.is_empty(), "not seen: {source}");
        }
        // The production use, a method of that name and a test's own `fn var`
        // are not host reads.
        let fine = [
            "use std::env::var;\nfn prod() { var(\"X\"); }\n#[cfg(test)]\nmod m {}\n",
            "use std::env::var;\n#[cfg(test)]\nmod m { fn var() {} #[test] fn t() { x.var(); } }\n",
            "use std::env::var;\n#[cfg(test)]\nmod m { #[test] fn t() {\n// hermetic: the test set it\nsuper::var(\"X\"); } }\n",
        ];
        for source in fine {
            let found = scan(source, false);
            assert!(found.is_empty(), "wrongly seen: {source}: {found:?}");
        }
    }

    /// Test code is every module a test module declares, however the file is
    /// found (a `#[path]`, a nested dir, another attribute in between), and
    /// every file under `tests/`, a `fixtures` dir included: each file below
    /// reads the host, and only the test-code ones are flagged for it.
    #[test]
    fn test_modules_are_followed_to_their_files() {
        let read = "fn r() { std::env::var(\"X\"); }\n";
        let lib = format!(
            "mod prod;\n#[cfg(test)]\nmod unit;\n#[cfg(test)]\n#[path = \"support.rs\"]\nmod support;\n\
             #[path = \"hooks.rs\"] #[cfg(all(test, unix))] mod hooks;\n{read}"
        );
        let unit = format!("mod child;\n#[path = \"loose.rs\"] mod loose;\n{read}");
        let child = format!("mod grandchild;\n{read}");
        let test_code = [
            "src/unit.rs",
            "src/unit/child.rs",
            "src/unit/child/grandchild.rs",
            "src/loose.rs",
            "src/support.rs",
            "src/hooks.rs",
            "tests/fixtures/helper.rs",
        ];
        let mut files: Vec<(&str, &str)> = vec![
            ("src/lib.rs", &lib),
            ("src/prod.rs", read),
            ("src/unit.rs", &unit),
            ("src/unit/child.rs", &child),
        ];
        for file in &test_code[2..] {
            files.push((*file, read));
        }
        let root = workspace("follow", &files);
        let (_, stdout) = lint(&root);
        for file in test_code {
            assert!(
                !breaks(&stdout, file).is_empty(),
                "{file} is test code: {stdout}"
            );
        }
        for file in ["src/lib.rs", "src/prod.rs"] {
            assert!(breaks(&stdout, file).is_empty(), "{file} is not: {stdout}");
        }
    }

    /// An out-of-line module declared inside an inline `#[cfg(test)]` module
    /// is test code, found under the inline module's name.
    #[test]
    fn a_module_inside_an_inline_test_module_is_scanned_whole() {
        let read = "fn r() { std::env::var(\"X\"); }\n";
        let root = workspace(
            "inline",
            &[
                (
                    "src/lib.rs",
                    "mod prod { mod other; }\n#[cfg(test)]\nmod unit { mod support; }\n",
                ),
                ("src/unit/support.rs", read),
                ("src/prod/other.rs", read),
            ],
        );
        let (_, stdout) = lint(&root);
        assert!(
            !breaks(&stdout, "src/unit/support.rs").is_empty(),
            "{stdout}"
        );
        assert!(breaks(&stdout, "src/prod/other.rs").is_empty(), "{stdout}");
    }

    /// The repo's own `src/test_wait.rs`, which the test-only `src/testing.rs`
    /// loads by `#[path]`, is test code whole, so its host read needs the
    /// `hermetic:` line it has.
    #[test]
    fn the_wait_module_testing_loads_is_scanned_whole() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let text = std::fs::read_to_string(src.join("test_wait.rs")).unwrap();
        let bare = text.replace("hermetic:", "excuse:");
        let layout = |wait: &str| {
            let root = workspace(
                "wait",
                &[
                    ("src/lib.rs", "#[cfg(test)]\npub(crate) mod testing;\n"),
                    (
                        "src/testing.rs",
                        "#[path = \"test_wait.rs\"]\npub(crate) mod wait;\n",
                    ),
                    ("src/test_wait.rs", wait),
                ],
            );
            breaks(&lint(&root).1, "src/test_wait.rs")
        };
        assert!(layout(&text).is_empty());
        assert!(!layout(&bare).is_empty());
    }

    /// Test-only membership passes down every module a test-only module
    /// reaches (D-536-1): a `#[path]` child of a `#[path]` child of a test
    /// module is test code, and a `#[path]` in test code that loads a file
    /// outside `src/` and `tests/` is a break of its own, since the lint
    /// cannot check that file. A production `#[path]` there is no break.
    #[test]
    fn path_children_of_test_modules_are_followed_and_kept_in_src() {
        let read = "fn r() { std::env::var(\"X\"); }\n";
        let root = workspace(
            "path-chain",
            &[
                (
                    "src/lib.rs",
                    "#[cfg(test)]\nmod testing;\n#[path = \"../shared/prod.rs\"]\nmod prod;\n",
                ),
                (
                    "src/testing.rs",
                    "#[path = \"test_wait.rs\"]\nmod wait;\n\n#[path = \"../shared/outside.rs\"]\nmod outside;\n",
                ),
                (
                    "src/test_wait.rs",
                    "#[path = \"helpers/deep.rs\"]\nmod deep;\n",
                ),
                ("src/helpers/deep.rs", read),
                ("shared/outside.rs", read),
                ("shared/prod.rs", read),
            ],
        );
        let (passed, stdout) = lint(&root);
        assert!(!passed, "{stdout}");
        assert!(
            !breaks(&stdout, "src/helpers/deep.rs").is_empty(),
            "a #[path] grandchild of a test module is test code: {stdout}"
        );
        assert_eq!(
            breaks(&stdout, "src/testing.rs"),
            vec![(
                3,
                "`#[path = \"../shared/outside.rs\"]` loads a test module from outside the \
                 crate's src/, where this lint cannot check it: keep it under src/"
                    .to_string()
            )],
            "{stdout}"
        );
        assert!(breaks(&stdout, "src/lib.rs").is_empty(), "{stdout}");
    }

    /// A `#[path]` in an inline test module is relative to that module's
    /// directory, a raw-string path is read, an absolute path or one into
    /// another dir than the declaring crate's `src/` is a break.
    #[test]
    fn path_attributes_resolve_like_rustc_and_stay_in_the_crates_src() {
        let read = "fn r() { std::env::var(\"X\"); }\n";
        let root = workspace(
            "path-forms",
            &[
                (
                    "src/lib.rs",
                    "#[cfg(test)]\nmod tests {\n    #[path = \"helper.rs\"]\n    mod helper;\n}\n\
                     #[cfg(test)]\n#[path = r#\"raw.rs\"#]\nmod raw;\n\
                     #[cfg(test)]\n#[path = \"/outside/abs.rs\"]\nmod abs;\n\
                     #[cfg(test)]\n#[path = \"../tests/own.rs\"]\nmod own;\n",
                ),
                ("src/tests/helper.rs", read),
                ("src/raw.rs", read),
                ("tests/own.rs", "fn ok() {}\n"),
            ],
        );
        let (passed, stdout) = lint(&root);
        assert!(!passed, "{stdout}");
        assert!(
            !breaks(&stdout, "src/tests/helper.rs").is_empty(),
            "{stdout}"
        );
        assert!(!breaks(&stdout, "src/raw.rs").is_empty(), "{stdout}");
        let lib: Vec<usize> = breaks(&stdout, "src/lib.rs").iter().map(|b| b.0).collect();
        assert_eq!(lib, vec![9, 12], "{stdout}");
    }

    /// Reading the host is caught however it is spelled: an import of the
    /// function, spaces in the path, a renamed module, a glob.
    #[test]
    fn the_lint_sees_every_spelling_of_a_host_read() {
        let spellings = [
            "use std::env::var;\nfn t() { var(\"YARD_TOKEN\"); }",
            "fn t() { std::env :: var (\"YARD_TOKEN\"); }",
            "fn t() { std::env\n    ::var_os(\"X\"); }",
            "use std::env::{self, vars_os};\nfn t() { vars_os(); }",
            "use std::{env::{self as e, var as v}};\nfn t() { v(\"X\"); }",
            "use std::env::*;\nfn t() { var(\"X\"); }",
            "use std::env as e;\nfn t() { e::var(\"X\"); }",
            "use std::env::temp_dir;\nfn t() { temp_dir(); }",
            "fn t() { let read = std::env::var; read(\"X\"); }",
            "use std::process::Command as C;\nfn t() { C::new(\"git\"); }",
            "fn t() { std::process::Command\n    ::new (\"git\"); }",
        ];
        for source in spellings {
            assert!(!scan(source, true).is_empty(), "not seen: {source}");
        }
        let fine = [
            "use std::env;\nfn t() { env::set_var(\"X\", \"1\"); env::args(); }",
            "fn t() { let my_env = 1; hermetic::opt_in(\"X\"); }",
            "fn t() { // hermetic: set by the test\n std::env::var(\"X\"); }",
        ];
        for source in fine {
            let found = scan(source, true);
            assert!(found.is_empty(), "wrongly seen: {source}: {found:?}");
        }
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
