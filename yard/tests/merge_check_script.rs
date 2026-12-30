//! `scripts/merge-check.sh` checks migration versions on the merged tree,
//! without compiling it. Other quick scans run in its caller.

use crate::hermetic;
use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn script(crate_dir: &Path) -> Output {
    hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/merge-check.sh"))
        .arg(crate_dir)
        .env("CARGO", "true")
        .output()
        .unwrap()
}

struct Crate(PathBuf);

impl Crate {
    fn with(name: &str, names: &[&str]) -> Crate {
        let root = hermetic::temp_path(&format!("merge-check-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let migrations = root.join("store/src/store/migrations");
        std::fs::create_dir_all(&migrations).unwrap();
        std::fs::copy(
            Path::new(CRATE).join("store/src/store/migration_checks.rs"),
            root.join("store/src/store/migration_checks.rs"),
        )
        .unwrap();
        for name in names {
            std::fs::write(migrations.join(format!("{name}.sql")), "").unwrap();
        }
        Crate(root)
    }
}

impl Drop for Crate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_migrations_in_this_tree_pass() {
    let output = script(Path::new(CRATE));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
}

#[test]
fn two_files_with_one_version_fail_naming_both() {
    let tree = Crate::with(
        "clash",
        &[
            "0001_tickets",
            "202612071600_role_alerts",
            "202612071600_ticket_waits",
            "202612071601_search",
        ],
    );
    let output = script(&tree.0);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("202612071600_role_alerts.sql"), "{text}");
    assert!(text.contains("202612071600_ticket_waits.sql"), "{text}");
    assert!(!text.contains("202612071601_search.sql"), "{text}");
}

const LISTED_CHECKS: &str = r#"const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[
    (
        "202612031900",
        &["job_tier", "topic_members"],
        "one changes jobs, the other rebuilds posts",
    ),
];
"#;

fn listed_crate(name: &str, names: &[&str]) -> Crate {
    let tree = Crate::with(name, names);
    std::fs::write(
        tree.0.join("store/src/store/migration_checks.rs"),
        LISTED_CHECKS,
    )
    .unwrap();
    tree
}

#[test]
fn a_listed_shared_version_passes_and_a_third_file_at_it_fails() {
    let listed = ["202612031900_job_tier", "202612031900_topic_members"];
    let tree = listed_crate("listed", &listed);
    let output = script(&tree.0);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let tree = listed_crate("third", &[listed[0], listed[1], "202612031900_third"]);
    let output = script(&tree.0);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("202612031900_third.sql"), "{text}");
}

#[test]
fn moved_main_does_not_run_cargo() {
    let tree = Crate::with("moved-main", &["0001_tickets"]);
    let git = |args: &[&str]| {
        let output = hermetic::command("git")
            .current_dir(&tree.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["checkout", "-q", "-b", "pr"]);
    std::fs::write(tree.0.join("branch"), "branch").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "branch"]);
    git(&["checkout", "-q", "main"]);
    std::fs::write(tree.0.join("main"), "main").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "main moves"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&["checkout", "-q", "pr"]);
    git(&["merge", "-q", "--no-edit", "refs/remotes/origin/main"]);

    let output = hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/merge-check.sh"))
        .arg(&tree.0)
        .env("CARGO", "false")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}
