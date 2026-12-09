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

    /// Two children get two homes and two temp dirs: what one writes under
    /// `$HOME` or a fixed name under `$TMPDIR`, the next does not see.
    #[test]
    fn a_child_writes_to_a_home_and_temp_dir_no_other_child_sees() {
        let run = || {
            let out = command("sh")
                .args(["-c", "ls -A \"$HOME\" \"$TMPDIR\"; touch \"$HOME/probe\" \"$TMPDIR/probe\"; echo $HOME $TMPDIR"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let (first, second) = (run(), run());
        for out in [&first, &second] {
            assert!(!out.contains("probe"), "left by another child: {out}");
        }
        let places = |out: &str| out.lines().last().unwrap().to_string();
        assert_ne!(places(&first), places(&second));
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

    /// What test code may not do, and what to do instead: a regex over the
    /// code (comments and string literals blanked) and the advice. Each
    /// spelling that reaches the same function is one rule's: a path with
    /// spaces in it, an import by name, in braces or by glob, and a rename
    /// with `as`. A line, or the line above it, that says `hermetic:` and why
    /// is let through: a variable the test itself set for a child, or an
    /// opt-in switch for a test that needs the host.
    const RULES: &[(&str, &str)] = &[
        (
            r"\bCommand\s*::\s*new\b|\bCommand\s+as\s",
            "start a child with testing::command, which clears its environment",
        ),
        (
            r"\btemp_dir\s*\(\s*\)",
            "make scratch paths with testing::TempDir or testing::temp_path",
        ),
        (
            r"\benv\s*::\s*(var|var_os|vars|vars_os|temp_dir)\b",
            "a test reads only variables it sets",
        ),
        (
            r"\buse\s[^;]*\benv\s*::\s*\{[^}]*\b(var|var_os|vars|vars_os|temp_dir)\b",
            "a test reads only variables it sets",
        ),
        (
            r"\buse\s[^;]*\benv\s*::\s*\*",
            "a test reads only variables it sets",
        ),
        (r"\benv\s+as\s", "a test reads only variables it sets"),
    ];

    /// The workspace's source and test dirs, from the members its manifest
    /// names: a package added to the workspace is checked too.
    fn roots(manifest: &Path) -> Vec<std::path::PathBuf> {
        let text = std::fs::read_to_string(manifest.join("Cargo.toml")).unwrap();
        let toml: toml::Table = text.parse().unwrap();
        let members = toml["workspace"]["members"].as_array().unwrap();
        members
            .iter()
            .map(|member| manifest.join(member.as_str().unwrap()))
            .flat_map(|dir| [dir.join("src"), dir.join("tests")])
            .filter(|dir| dir.is_dir())
            .collect()
    }

    /// Where each rule matches in test code `code`, as `(line, rule's advice)`
    /// with the line counted from 0 and none a `hermetic:` line's.
    fn violations(text: &str, code: &str, regions: &[(usize, usize)]) -> Vec<(usize, String)> {
        let lines: Vec<&str> = text.lines().collect();
        let mut found = Vec::new();
        for &(start, end) in regions {
            for (rule, why) in RULES {
                let rule = regex::Regex::new(rule).unwrap();
                for hit in rule.find_iter(&code[start..end]) {
                    let line = code[..start + hit.start()].matches('\n').count();
                    let excused = lines[line].contains("hermetic:")
                        || (line > 0 && lines[line - 1].contains("hermetic:"));
                    if !excused {
                        found.push((line, format!("`{}`: {why}", hit.as_str())));
                    }
                }
            }
        }
        found
    }

    /// The whole check on one source file: where it breaks a rule in its test
    /// code, as `(line, advice)`. `whole` is a file that is test code whole.
    /// In any other file the test code is what sits under a test attribute,
    /// and a `#[test]` outside a `#[cfg(test)]` module is itself a violation:
    /// the helpers beside it are no test attribute's, and would go unread.
    fn scan(text: &str, whole: bool) -> Vec<(usize, String)> {
        let code = code_only(text);
        if whole {
            return violations(text, &code, &[(0, code.len())]);
        }
        let mut found = violations(text, &code, &test_regions(&code));
        let modules = item_regions(&code, cfg_test_attributes(&code));
        for at in test_fn_attributes(&code) {
            if !modules.iter().any(|&(start, end)| at >= start && at < end) {
                let line = code[..at].matches('\n').count();
                found.push((
                    line,
                    "a #[test] outside a #[cfg(test)] module: put it in one, \
                     so the helpers it calls are checked too"
                        .to_string(),
                ));
            }
        }
        found
    }

    /// No test code starts a child, makes a temp dir or reads the host's
    /// environment except through the helpers in `testing/hermetic.rs`: a test
    /// that does would pass here and fail on a host whose environment differs.
    /// Every package of the workspace is checked, not this one alone.
    #[test]
    fn test_code_reaches_the_host_only_through_the_helpers() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for root in roots(manifest) {
            rust_files(&root, &mut files);
        }
        let test_files = test_files(&files);
        let mut found = Vec::new();
        for file in &files {
            if file.ends_with("src/testing/hermetic.rs") {
                continue;
            }
            let text = std::fs::read_to_string(file).unwrap();
            let name = file.strip_prefix(manifest).unwrap().display();
            for (line, what) in scan(&text, test_files.contains(file)) {
                found.push(format!("{name}:{}: {what}", line + 1));
            }
        }
        found.sort();
        found.dedup();
        assert!(
            found.is_empty(),
            "test code goes around the helpers:\n{}",
            found.join("\n")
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
        let code = code_only(source);
        let regions = test_regions(&code);
        assert_eq!(regions.len(), 1);
        let (start, end) = regions[0];
        let test = &code[start..end];
        assert_eq!(test.matches("Command::new(").count(), 0);
        assert_eq!(test.matches("temp_dir()").count(), 1);
        assert_eq!(test.matches("env::var(").count(), 1);
        assert!(code[end..].contains("temp_dir()"));
        let lines: Vec<usize> = violations(source, &code, &regions)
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
            let code = code_only(source);
            let found = violations(source, &code, &[(0, code.len())]);
            assert!(!found.is_empty(), "not seen: {source}");
        }
        let fine = [
            "use std::env;\nfn t() { env::set_var(\"X\", \"1\"); env::args(); }",
            "fn t() { let my_env = 1; hermetic::opt_in(\"X\"); }",
            "fn t() { // hermetic: set by the test\n std::env::var(\"X\"); }",
        ];
        for source in fine {
            let code = code_only(source);
            let found = violations(source, &code, &[(0, code.len())]);
            assert!(found.is_empty(), "wrongly seen: {source}: {found:?}");
        }
    }

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name() != Some("fixtures".as_ref()) {
                    rust_files(&path, out);
                }
            } else if path.extension() == Some("rs".as_ref()) {
                out.push(path);
            }
        }
    }

    /// The source files that are test code whole: named `tests`, under a dir
    /// so named, or a module another file declares under `#[cfg(test)]`, and
    /// every file under such a module's dir.
    fn test_files(files: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
        let mut dirs = Vec::new();
        let mut whole = Vec::new();
        for file in files {
            let code = code_only(&std::fs::read_to_string(file).unwrap());
            let stem = file.file_stem().unwrap().to_str().unwrap();
            let own_dir = if ["mod", "lib", "main"].contains(&stem) {
                file.parent().unwrap().to_path_buf()
            } else {
                file.with_extension("")
            };
            for at in cfg_test_attributes(&code) {
                let rest = code[at..].trim_start_matches(|c: char| c != ']');
                let rest = rest[1..].trim_start();
                let rest = rest.strip_prefix("pub(crate) ").unwrap_or(rest);
                let rest = rest.strip_prefix("pub ").unwrap_or(rest);
                let Some(rest) = rest.strip_prefix("mod ") else {
                    continue;
                };
                let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
                let (name, tail) = rest.split_at(end.unwrap_or(rest.len()));
                if tail.trim_start().starts_with(';') {
                    whole.push(own_dir.join(format!("{name}.rs")));
                    dirs.push(own_dir.join(name));
                }
            }
            if stem == "tests" || file.components().any(|c| c.as_os_str() == "tests") {
                whole.push(file.clone());
            }
        }
        // A file under a test module's own dir is part of that module.
        whole.extend(
            files
                .iter()
                .filter(|f| dirs.iter().any(|d| f.starts_with(d)))
                .cloned(),
        );
        whole
    }

    /// Where each `#[cfg(test)]` (or `#[cfg(all(test, ...))]`) attribute
    /// starts in `code`, with whitespace allowed wherever Rust allows it.
    fn cfg_test_attributes(code: &str) -> Vec<usize> {
        let re = regex::Regex::new(r"#\s*\[\s*cfg\s*\(\s*(all\s*\(\s*)?test\b").unwrap();
        re.find_iter(code).map(|hit| hit.start()).collect()
    }

    /// Where each `#[test]` (or `#[tokio::test]`) attribute starts in `code`.
    fn test_fn_attributes(code: &str) -> Vec<usize> {
        let re = regex::Regex::new(r"#\s*\[\s*(\w+\s*::\s*)*test\s*\]").unwrap();
        re.find_iter(code).map(|hit| hit.start()).collect()
    }

    /// The spans of `code` that are test code: the item under each test
    /// attribute, a `cfg(test)` or a `#[test]`.
    fn test_regions(code: &str) -> Vec<(usize, usize)> {
        let mut starts = cfg_test_attributes(code);
        starts.extend(test_fn_attributes(code));
        starts.sort_unstable();
        item_regions(code, starts)
    }

    /// The spans of `code` the items under the attributes at `starts` cover:
    /// from the attribute to the brace that closes the item's body, or to the
    /// `;` of an item without one, such as `mod tests;` or a `use`: an import
    /// under `#[cfg(test)]` is test code, and what it names is read as such.
    fn item_regions(code: &str, starts: Vec<usize>) -> Vec<(usize, usize)> {
        let mut regions: Vec<(usize, usize)> = Vec::new();
        for at in starts {
            if regions.iter().any(|&(start, end)| at >= start && at < end) {
                continue;
            }
            let after = at + 2;
            let Some(open) = code[after..].find(['{', ';']).map(|i| after + i) else {
                continue;
            };
            if &code[open..=open] == ";" {
                regions.push((at, open + 1));
                continue;
            }
            let mut depth = 0usize;
            for (i, c) in code[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            regions.push((at, open + i + 1));
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        regions
    }

    /// `text` with every comment and the inside of every string and char
    /// literal turned to spaces, newlines kept: byte offsets and line numbers
    /// stay those of `text`, and a brace or a rule in a literal is not code.
    fn code_only(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = bytes.to_vec();
        let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
            for b in &mut out[from..to] {
                if *b != b'\n' {
                    *b = b' ';
                }
            }
        };
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            if rest.starts_with(b"//") {
                let end = rest
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(bytes.len(), |n| i + n);
                blank(&mut out, i, end);
                i = end;
            } else if rest.starts_with(b"/*") {
                let mut depth = 0;
                let mut j = i;
                while j < bytes.len() {
                    if bytes[j..].starts_with(b"/*") {
                        depth += 1;
                        j += 2;
                    } else if bytes[j..].starts_with(b"*/") {
                        depth -= 1;
                        j += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
                blank(&mut out, i, j);
                i = j;
            } else if (rest.starts_with(b"r\"")
                || rest.starts_with(b"r#")
                || rest.starts_with(b"br"))
                && (i == 0 || !is_ident(bytes[i - 1]))
                && raw_string_end(bytes, i).is_some()
            {
                let end = raw_string_end(bytes, i).unwrap();
                blank(&mut out, i + 1, end);
                i = end;
            } else if rest[0] == b'"' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                blank(&mut out, i + 1, j);
                i = j + 1;
            } else if rest[0] == b'\'' {
                // A char literal closes within a few bytes; a lifetime does not.
                let close = if rest.get(1) == Some(&b'\\') {
                    rest.iter().skip(3).position(|&b| b == b'\'').map(|n| n + 3)
                } else {
                    let width = text[i + 1..].chars().next().map_or(1, char::len_utf8);
                    (rest.get(1 + width) == Some(&b'\'')).then_some(1 + width)
                };
                match close {
                    Some(n) if n <= 12 => {
                        blank(&mut out, i + 1, i + n);
                        i += n + 1;
                    }
                    _ => i += 1,
                }
            } else {
                i += 1;
            }
        }
        // Only ASCII bytes were replaced, by ASCII, but a multi-byte char in
        // a literal is blanked a byte at a time.
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_ident(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }

    /// The end, one past the closing quote and hashes, of the raw string
    /// literal starting at `i`, if one does.
    fn raw_string_end(bytes: &[u8], i: usize) -> Option<usize> {
        let mut j = i + if bytes[i] == b'b' { 2 } else { 1 };
        let hashes = bytes[j..].iter().take_while(|&&b| b == b'#').count();
        j += hashes;
        if bytes.get(j) != Some(&b'"') {
            return None;
        }
        let mut close = vec![b'"'];
        close.extend(std::iter::repeat_n(b'#', hashes));
        let end = bytes[j + 1..]
            .windows(close.len())
            .position(|w| w == close.as_slice())?;
        Some(j + 1 + end + close.len())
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
