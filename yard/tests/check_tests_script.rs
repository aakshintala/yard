//! `scripts/check-tests.sh` (t-864): a libtest name runs in yard/ and, when
//! yard/ ran no test of that name, in app/, so a failed app test's rerun and
//! base run run it, not zero tests, and a yard test's rerun does not build
//! app/.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn a_libtest_name_runs_in_the_workspace_that_has_it_and_a_failure_there_fails_the_script() {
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
    // A cargo that logs where it ran and with what, prints a `test <name> ... ok`
    // line for each name its workspace has (HAS_yard, HAS_app), and fails in
    // the workspace FAIL_IN names.
    let cargo = bin.join("cargo");
    std::fs::write(
        &cargo,
        format!(
            "#!/bin/sh\nw=$(basename \"$PWD\")\necho \"$w $*\" >> '{}'\nhas=$(eval echo \"\\$HAS_$w\")\nfor a in \"$@\"; do case \" $has \" in *\" $a \"*) echo \"test $a ... ok\";; esac; done\n[ \"$FAIL_IN\" = \"$w\" ] && exit 101\nexit 0\n",
            root.join("ran").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cargo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), hermetic::SYSTEM_PATH);
    let run = |names: &[&str], fail_in: &str| {
        let _ = std::fs::remove_file(root.join("ran"));
        let out = hermetic::command("bash")
            .arg(root.join("yard/scripts/check-tests.sh"))
            .args(names)
            .env("PATH", &path)
            .env("HAS_yard", "store::b")
            .env("HAS_app", "ui::cards::tests::a")
            .env("FAIL_IN", fail_in)
            .output()
            .unwrap();
        let ran = std::fs::read_to_string(root.join("ran")).unwrap_or_default();
        (out, ran)
    };
    // One yard test and one app test: app runs only the name yard lacks.
    let both = ["ui::cards::tests::a", "store::b"];
    let (ok, ran) = run(&both, "");
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(
        ran,
        "yard test -- --exact ui::cards::tests::a store::b\napp test -- --exact ui::cards::tests::a\n"
    );
    // A failure in app fails the script.
    let (failed, _) = run(&both, "app");
    assert!(!failed.status.success(), "{failed:?}");
    // A yard test alone does not build app, so a broken app cannot fail it.
    let (yard_only, ran) = run(&["store::b"], "app");
    assert!(yard_only.status.success(), "{yard_only:?}");
    assert_eq!(ran, "yard test -- --exact store::b\n");
    // A failure in yard fails the script.
    let (failed, _) = run(&["store::b"], "yard");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!failed.status.success(), "{failed:?}");
}
