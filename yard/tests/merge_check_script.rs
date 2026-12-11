//! `scripts/merge-check.sh`, yard's repo's `merge_check`: it fails, naming
//! both files, when two migrations share a version outside SHARED_VERSIONS.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn script(crate_dir: &Path) -> Output {
    hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/merge-check.sh"))
        .arg(crate_dir)
        .output()
        .unwrap()
}

/// A crate dir under the temp dir holding the real `migration_checks.rs`
/// and an empty migration file for each of `names`. Removed on drop.
struct Crate(PathBuf);

impl Crate {
    fn with(name: &str, names: &[&str]) -> Crate {
        let root = hermetic::temp_path(&format!("merge-check-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let migrations = root.join("src/store/migrations");
        std::fs::create_dir_all(&migrations).unwrap();
        std::fs::copy(
            Path::new(CRATE).join("src/store/migration_checks.rs"),
            root.join("src/store/migration_checks.rs"),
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

#[test]
fn a_listed_shared_version_passes_and_a_third_file_at_it_fails() {
    let listed = ["202612031900_job_tier", "202612031900_topic_members"];
    let tree = Crate::with("listed", &listed);
    let output = script(&tree.0);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let tree = Crate::with("third", &[listed[0], listed[1], "202612031900_third"]);
    let output = script(&tree.0);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("202612031900_third.sql"), "{text}");
}
