//! Helpers the crate's own tests share. The ones that keep a test hermetic,
//! its children, temp dirs and `yard` binary, are in [`hermetic`], which the
//! integration tests include too. The tests here fail on test code that goes
//! around them.

#[path = "testing/hermetic.rs"]
mod hermetic;

pub(crate) use hermetic::*;

mod tests {
    use super::*;
    use std::path::Path;

    /// The build runs cargo by an absolute path with a cleared environment
    /// that only holds what was fixed at compile time, so a test that changes
    /// `PATH` or `RUSTC` in the process cannot reach it.
    #[test]
    fn the_build_does_not_inherit_the_test_processs_environment() {
        let cargo = std::ffi::OsStr::new(env!("CARGO"));
        let command = build_command(cargo, Path::new("/t/target/debug/yard"));
        assert!(Path::new(command.get_program()).is_absolute());
        let allowed = [
            "PATH",
            "HOME",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "RUSTUP_TOOLCHAIN",
            "RUSTC",
            "RUSTC_WRAPPER",
        ];
        for (name, value) in command.get_envs() {
            let name = name.to_str().unwrap();
            assert!(allowed.contains(&name), "{name} is set");
            assert!(value.is_some(), "{name} is removed, not pinned");
        }
        if let Some(path) = option_env!("PATH") {
            let set = command.get_envs().find(|(n, _)| *n == "PATH");
            assert_eq!(set.and_then(|(_, v)| v), Some(std::ffi::OsStr::new(path)));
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
        let home = temp_root().join("home");
        assert!(text.contains(&format!("HOME={}\n", home.display())));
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

    /// The `yard` binary is there and runs, whatever way the tests were built.
    #[test]
    fn the_yard_binary_runs() {
        let out = command(yard_binary()).arg("--help").output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    /// What test code may not do, and what to do instead. A line, or the line
    /// above it, that says `hermetic:` and why is let through: a variable the
    /// test itself set for a child, or an opt-in switch for a test that needs
    /// the host.
    const RULES: &[(&str, &str)] = &[
        (
            "Command::new(",
            "start a child with testing::command, which clears its environment",
        ),
        (
            "temp_dir()",
            "make scratch paths with testing::TempDir or testing::temp_path",
        ),
        ("env::var(", "a test reads only variables it sets"),
        ("env::var_os(", "a test reads only variables it sets"),
        ("env::vars(", "a test reads only variables it sets"),
        ("env::vars_os(", "a test reads only variables it sets"),
    ];

    /// No test code starts a child, makes a temp dir or reads the host's
    /// environment except through the helpers in `testing/hermetic.rs`: a test
    /// that does would pass here and fail on a host whose environment differs.
    #[test]
    fn test_code_reaches_the_host_only_through_the_helpers() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        rust_files(&manifest.join("src"), &mut files);
        let src_files = files.clone();
        rust_files(&manifest.join("tests"), &mut files);
        let test_files = test_files(&src_files);
        let mut found = Vec::new();
        for file in &files {
            if file.ends_with("src/testing/hermetic.rs") {
                continue;
            }
            let text = std::fs::read_to_string(file).unwrap();
            let code = code_only(&text);
            let regions = if file.starts_with(manifest.join("tests")) || test_files.contains(file) {
                vec![(0, code.len())]
            } else {
                test_regions(&code)
            };
            let lines: Vec<&str> = text.lines().collect();
            for (start, end) in regions {
                for (rule, why) in RULES {
                    let mut at = start;
                    while let Some(hit) = code[at..end].find(rule) {
                        let offset = at + hit;
                        at = offset + rule.len();
                        let line = code[..offset].matches('\n').count();
                        let excused = lines[line].contains("hermetic:")
                            || (line > 0 && lines[line - 1].contains("hermetic:"));
                        if !excused {
                            let name = file.strip_prefix(manifest).unwrap().display();
                            found.push(format!("{name}:{}: `{rule}`: {why}", line + 1));
                        }
                    }
                }
            }
        }
        found.sort();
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

    /// Where each `#[cfg(test)]` or `#[cfg(all(test, ...))]` starts in `code`.
    fn cfg_test_attributes(code: &str) -> Vec<usize> {
        let mut found = Vec::new();
        for pattern in ["#[cfg(test)]", "#[cfg(all(test"] {
            found.extend(code.match_indices(pattern).map(|(at, _)| at));
        }
        found.sort();
        found
    }

    /// The spans of `code` an item under `#[cfg(test)]` covers: from the
    /// attribute to the brace that closes the item's body. An item that ends
    /// in `;` first, such as `mod tests;` or a `use`, covers nothing here.
    fn test_regions(code: &str) -> Vec<(usize, usize)> {
        let mut regions: Vec<(usize, usize)> = Vec::new();
        for at in cfg_test_attributes(code) {
            if regions.iter().any(|&(start, end)| at >= start && at < end) {
                continue;
            }
            let after = at + 2;
            let Some(open) = code[after..].find(['{', ';']).map(|i| after + i) else {
                continue;
            };
            if &code[open..=open] == ";" {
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
