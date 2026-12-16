//! `scripts/check-tests.sh` (t-864): a libtest name runs in each of the two
//! workspaces whose check runs cargo test, so a failed app test's rerun and
//! base run run it, not zero tests.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn a_libtest_name_runs_in_yard_and_in_app_and_a_failure_in_either_fails_the_script() {
    let root = hermetic::temp_path("check-tests-script");
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(root.join("yard/scripts")).unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("scripts/check-tests.sh"),
        root.join("yard/scripts/check-tests.sh"),
    )
    .unwrap();
    // A cargo that logs where it ran and with what, and fails in app/ when
    // asked to.
    let cargo = bin.join("cargo");
    std::fs::write(
        &cargo,
        format!(
            "#!/bin/sh\necho \"$(basename \"$PWD\") $*\" >> '{}'\n[ -n \"$FAIL_IN\" ] && [ \"$(basename \"$PWD\")\" = \"$FAIL_IN\" ] && exit 101\nexit 0\n",
            root.join("ran").display()
        ),
    )
    .unwrap();
    std::process::Command::new("chmod")
        .arg("+x")
        .arg(&cargo)
        .status()
        .unwrap();
    let path = format!("{}:{}", bin.display(), hermetic::SYSTEM_PATH);
    let run = |fail_in: &str| {
        hermetic::command("bash")
            .arg(root.join("yard/scripts/check-tests.sh"))
            .args(["ui::cards::tests::a", "store::b"])
            .env("PATH", &path)
            .env("FAIL_IN", fail_in)
            .output()
            .unwrap()
    };
    let ok = run("");
    let ran = std::fs::read_to_string(root.join("ran")).unwrap();
    let failed = run("app");
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(
        ran,
        "yard test -- --exact ui::cards::tests::a store::b\napp test -- --exact ui::cards::tests::a store::b\n"
    );
    assert!(!failed.status.success(), "{failed:?}");
}
