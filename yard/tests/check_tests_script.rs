//! `scripts/check-tests.sh` (t-864): a libtest name runs in the workspace that
//! has it. A name yard/ ran no test of runs in app/, when it exists; a yard
//! test's rerun does not build app/. Each run is a real `cargo test` of a tiny
//! crate, so an app/ that does not compile shows whether it was built.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A repo root with the script, a `yard/` crate whose test is `store::b`, and,
/// when `app` is given, an `app/` crate with that source.
fn repo(app: Option<&str>) -> PathBuf {
    let root = hermetic::temp_path("check-tests-script");
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    std::fs::create_dir_all(root.join("yard/scripts")).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("scripts/check-tests.sh"),
        root.join("yard/scripts/check-tests.sh"),
    )
    .unwrap();
    let manifest = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n")
    };
    write("yard/Cargo.toml", &manifest("tiny_yard"));
    write(
        "yard/src/lib.rs",
        "#[cfg(test)]\nmod store {\n    #[test]\n    fn b() {}\n}\n",
    );
    if let Some(source) = app {
        write("app/Cargo.toml", &manifest("tiny_app"));
        write("app/src/lib.rs", source);
    }
    root
}

/// The script run on `names` in `root`, with the real cargo the host has, or
/// `None` when it has none.
fn run(root: &Path, names: &[&str]) -> Option<(bool, String)> {
    hermetic::find_tool("cargo")?;
    let mut command = hermetic::command("bash");
    command
        .arg(root.join("yard/scripts/check-tests.sh"))
        .args(names)
        .env_clear()
        .envs(hermetic::build_env(std::env::vars_os()))
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    let out = command.output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    Some((out.status.success(), text))
}

const APP_OK: &str = "#[cfg(test)]\nmod ui {\n    #[test]\n    fn t() {}\n}\n";

#[test]
fn a_yard_name_reruns_in_yard_without_building_app() {
    // An app/ that does not compile: building it would fail the script.
    let root = repo(Some("compile_error!(\"app must not be built\");\n"));
    let Some((ok, out)) = run(&root, &["store::b"]) else {
        eprintln!("skipped: no cargo on PATH");
        return;
    };
    assert!(ok, "{out}");
    assert!(out.contains("test store::b ... ok"), "{out}");
    assert!(!out.contains("app must not be built"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_app_name_reruns_in_app_and_a_yard_name_beside_it_runs_in_yard() {
    let root = repo(Some(APP_OK));
    let Some((ok, out)) = run(&root, &["ui::t", "store::b"]) else {
        eprintln!("skipped: no cargo on PATH");
        return;
    };
    assert!(ok, "{out}");
    assert!(out.contains("test store::b ... ok"), "{out}");
    assert!(out.contains("test ui::t ... ok"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failure_in_app_fails_the_script() {
    let root = repo(Some(
        "#[cfg(test)]\nmod ui {\n    #[test]\n    fn t() { panic!(\"broken\"); }\n}\n",
    ));
    let Some((ok, out)) = run(&root, &["ui::t"]) else {
        eprintln!("skipped: no cargo on PATH");
        return;
    };
    assert!(!ok, "{out}");
    assert!(out.contains("test ui::t ... FAILED"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_name_in_neither_workspace_prints_no_line_and_a_repo_without_app_skips_it() {
    let root = repo(None);
    let Some((ok, out)) = run(&root, &["ui::t"]) else {
        eprintln!("skipped: no cargo on PATH");
        return;
    };
    assert!(ok, "{out}");
    assert!(!out.contains("test ui::t ... "), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A `scan:<name>` argument runs that scan alone, for a failed check's base
/// run (t-1531).
#[test]
fn a_scan_name_runs_its_scan_and_no_test() {
    let root = repo(None);
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    // Scan scripts as they were before they named their failures, as an older
    // base has them: the script names each scan that failed itself. `gone` is
    // a scan that base does not have, a usage error.
    write(
        "yard/scripts/repo-checks.sh",
        "echo \"ran $*\"\n[ \"$1\" = gone ] && exit 2\n[ \"$1\" = deploy ] && exit 0\n\
         echo \"repo-checks.sh: failed: $1\"\nexit 1\n",
    );
    write("yard/console/contract.sh", "echo ran the contract\n");
    let out = hermetic::command("bash")
        .arg(root.join("yard/scripts/check-tests.sh"))
        .args(["scan:hermetic", "scan:contract", "scan:gone", "scan:deploy"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{text}");
    for ran in ["hermetic", "the contract", "gone", "deploy"] {
        assert!(text.contains(&format!("ran {ran}\n")), "{text}");
    }
    let named = |text: &str| -> Vec<String> {
        text.lines()
            .filter_map(|line| line.strip_prefix("check-tests.sh: failed: "))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(named(&text), ["scan:hermetic"], "{text}");

    // The contract's older script printed only its findings.
    write(
        "yard/console/contract.sh",
        "echo 'contract.sh: a.json: missing b'\nexit 1\n",
    );
    let out = hermetic::command("bash")
        .arg(root.join("yard/scripts/check-tests.sh"))
        .arg("scan:contract")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert_eq!(named(&text), ["scan:contract"], "{text}");
    let _ = std::fs::remove_dir_all(&root);
}
