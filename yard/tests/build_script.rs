//! `build.rs` across checkouts (t-806): build slots share one cargo target
//! dir, so a build script compiled for one checkout runs again for the next
//! one that builds there. It must read the checkout cargo names when it runs,
//! not the one it was compiled in, which may be gone by then.

use crate::hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A checkout under `root` holding this crate's `build.rs`, the rule file it
/// includes, and one migration, `migration`.
fn checkout(root: &Path, migration: &str) {
    let testing = root.join("src/testing");
    let store_testing = root.join("store/src/testing");
    let migrations = root.join("store/src/store/migrations");
    std::fs::create_dir_all(&testing).unwrap();
    std::fs::create_dir_all(&store_testing).unwrap();
    std::fs::create_dir_all(&migrations).unwrap();
    std::fs::copy(Path::new(CRATE).join("build.rs"), root.join("build.rs")).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("store/build.rs"),
        root.join("store/build.rs"),
    )
    .unwrap();
    std::fs::copy(
        Path::new(CRATE).join("src/testing/build_env_allow.rs"),
        testing.join("build_env_allow.rs"),
    )
    .unwrap();
    std::fs::copy(
        Path::new(CRATE).join("store/src/testing/build_env_allow.rs"),
        store_testing.join("build_env_allow.rs"),
    )
    .unwrap();
    std::fs::write(migrations.join(format!("{migration}.sql")), "SELECT 1;\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", migration]);
}

/// Runs git in `dir` and returns its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = hermetic::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn a_build_script_compiled_in_one_checkout_reads_the_checkout_it_runs_for() {
    let scratch = hermetic::TempDir::new("build-script", "checkouts");
    let first = scratch.join("a");
    let second = scratch.join("b");
    let out_dir = scratch.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    checkout(&first, "0001_first");
    checkout(&second, "0002_second");
    let first_commit = git(&first, &["rev-parse", "--short=12", "HEAD"]);
    let second_commit = git(&second, &["rev-parse", "--short=12", "HEAD"]);
    assert_ne!(first_commit, second_commit);

    let script = scratch.join("build-script");
    let compiled = hermetic::toolchain_command("rustc")
        .args([
            "--edition",
            "2024",
            "--crate-name",
            "build_script_build",
            "-o",
        ])
        .arg(&script)
        .arg(first.join("build.rs"))
        .env("CARGO_MANIFEST_DIR", &first)
        .output()
        .expect("rustc runs");
    assert!(
        compiled.status.success(),
        "compiling build.rs failed: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let store_script = scratch.join("store-build-script");
    let compiled = hermetic::toolchain_command("rustc")
        .args(["--edition", "2024", "-o"])
        .arg(&store_script)
        .arg(first.join("store/build.rs"))
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{:?}", compiled);
    // The checkout it was compiled in is gone, as a deleted worktree is.
    std::fs::remove_dir_all(&first).unwrap();

    let ran = hermetic::command(&script)
        .env("CARGO_MANIFEST_DIR", &second)
        .env("OUT_DIR", &out_dir)
        .output()
        .expect("the build script runs");
    let stdout = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success(),
        "build script failed: {stdout}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let store_ran = hermetic::command(&store_script)
        .env("CARGO_MANIFEST_DIR", second.join("store"))
        .env("OUT_DIR", &out_dir)
        .output()
        .unwrap();
    assert!(store_ran.status.success(), "{:?}", store_ran);
    let stdout = format!("{}{}", stdout, String::from_utf8_lossy(&store_ran.stdout));
    let watched = format!(
        "cargo:rerun-if-changed={}",
        second.join("store/src/store/migrations").display()
    );
    assert!(stdout.contains(&watched), "{stdout}");
    // The stamp and the watched git paths are the second checkout's.
    assert!(
        stdout.contains(&format!("cargo:rustc-env=YARD_BUILD={second_commit}")),
        "{stdout}"
    );
    assert!(!stdout.contains(&first_commit), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "cargo:rerun-if-changed={}",
            second.join(".git/HEAD").display()
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "cargo:rerun-if-changed={}",
            second.join(".git/logs/HEAD").display()
        )),
        "{stdout}"
    );
    let listed = std::fs::read_to_string(out_dir.join("migrations.rs")).unwrap();
    assert!(listed.contains("\"0002_second\""), "{listed}");
    assert!(!listed.contains("0001_first"), "{listed}");
}

#[test]
fn packed_refs_only_watch_existing_paths() {
    let scratch = hermetic::TempDir::new("build-script", "packed-refs");
    let repo = scratch.join("repo");
    let out = scratch.join("out");
    std::fs::create_dir_all(&out).unwrap();
    checkout(&repo, "0001_initial");
    git(&repo, &["pack-refs", "--all"]);
    let script = scratch.join("script");
    let compiled = hermetic::toolchain_command("rustc")
        .args(["--edition", "2024", "-o"])
        .arg(&script)
        .arg(repo.join("build.rs"))
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run_script = || {
        let ran = hermetic::command(&script)
            .current_dir(&repo)
            .env("CARGO_MANIFEST_DIR", &repo)
            .env("OUT_DIR", &out)
            .env_remove("YARD_BUILD")
            .output()
            .unwrap();
        assert!(ran.status.success());
        String::from_utf8(ran.stdout).unwrap()
    };
    let stdout = run_script();
    let paths: Vec<_> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("cargo:rerun-if-changed="))
        .map(|path| repo.join(path))
        .collect();
    for path in &paths {
        assert!(
            path.exists(),
            "missing watched path: {}\n{stdout}",
            path.display()
        );
    }
    let snapshot = || {
        paths
            .iter()
            .map(|path| {
                if path.is_dir() {
                    let mut entries: Vec<_> = std::fs::read_dir(path)
                        .unwrap()
                        .map(|entry| entry.unwrap().file_name())
                        .collect();
                    entries.sort();
                    format!("{entries:?}").into_bytes()
                } else {
                    std::fs::read(path).unwrap()
                }
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot();
    let other = scratch.join("other");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    git(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "other commit"],
    );
    assert_eq!(
        before,
        snapshot(),
        "another worktree changed a watched path"
    );
    git(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "new commit"],
    );
    assert_ne!(
        before,
        snapshot(),
        "own commit did not change any watched path"
    );
    let after = run_script();
    let commit = git(&repo, &["rev-parse", "--short=12", "HEAD"]);
    assert!(
        after.contains(&format!("cargo:rustc-env=YARD_BUILD={commit}")),
        "{after}"
    );
    let full = git(&repo, &["rev-parse", "HEAD"]);
    assert!(
        after.contains(&format!("cargo:rustc-env=YARD_COMMIT={full}")),
        "{after}"
    );
    assert!(
        after.lines().any(
            |line| line.starts_with("cargo:rustc-env=YARD_VERSION=") && line.ends_with(&commit)
        ),
        "{after}"
    );
    assert_ne!(
        stdout
            .lines()
            .find(|line| line.starts_with("cargo:rustc-env=YARD_VERSION=")),
        after
            .lines()
            .find(|line| line.starts_with("cargo:rustc-env=YARD_VERSION="))
    );
}
