//! `scripts/quarantine-skips.sh` (t-969): it reads one file per entry from
//! `scripts/quarantine/` and prints libtest skips or a nextest filterset.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A copy of the script beside a `quarantine/` directory holding `entries`
/// (name, content) and a README.
fn setup(name: &str, entries: &[(&str, &str)]) -> PathBuf {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("quarantine");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("scripts/quarantine-skips.sh"),
        root.join("quarantine-skips.sh"),
    )
    .unwrap();
    std::fs::write(dir.join("README"), "the rule\n").unwrap();
    for (name, content) in entries {
        std::fs::write(dir.join(name), content).unwrap();
    }
    root
}

fn run(root: &Path, args: &[&str]) -> String {
    let out = hermetic::command("bash")
        .arg(root.join("quarantine-skips.sh"))
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

const ENTRIES: [(&str, &str); 2] = [
    ("a::tests::one", "t-1\n"),
    ("b::two", "t-2\nflakes under load\n"),
];

#[test]
fn each_entry_file_is_a_libtest_skip_and_the_readme_is_not() {
    let root = setup("quarantine-skips-libtest", &ENTRIES);
    assert_eq!(run(&root, &[]), "--skip\na::tests::one\n--skip\nb::two\n");
}

#[test]
fn nextest_excludes_each_entry_by_full_name() {
    let root = setup("quarantine-skips-nextest", &ENTRIES);
    assert_eq!(
        run(&root, &["--nextest"]),
        "not (test(=a::tests::one) | test(=b::two))\n"
    );
}

#[test]
fn an_empty_quarantine_skips_nothing() {
    let root = setup("quarantine-skips-empty", &[]);
    assert_eq!(run(&root, &[]), "");
    assert_eq!(run(&root, &["--nextest"]), "all()\n");
}
