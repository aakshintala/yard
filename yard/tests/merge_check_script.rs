//! `scripts/merge-check.sh`, yard's repo's `merge_check`: it fails, naming
//! both files, when two migrations share a version outside SHARED_VERSIONS,
//! and, when main has moved past the PR head, when clippy fails on the merge
//! with main and passes on main (DECISION-mergerecheck-1).

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn script(crate_dir: &Path) -> Output {
    // A cargo that passes: this tree's own clippy is CI's to run.
    hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/merge-check.sh"))
        .arg(crate_dir)
        .env("CARGO", "true")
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

/// A `SHARED_VERSIONS` block listing one group, as `migration_checks.rs`
/// writes it. The real list is empty since the squash (t-603).
const LISTED_CHECKS: &str = r#"const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[
    (
        "202612031900",
        &["job_tier", "topic_members"],
        "one changes jobs, the other rebuilds posts",
    ),
];
"#;

/// [`Crate::with`], its `migration_checks.rs` listing [`LISTED_CHECKS`].
fn listed_crate(name: &str, names: &[&str]) -> Crate {
    let tree = Crate::with(name, names);
    std::fs::write(tree.0.join("src/store/migration_checks.rs"), LISTED_CHECKS).unwrap();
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

/// A cargo whose clippy logs where it ran to `$CLIPPY_LOG` and fails when
/// the tree holds `broken`, or both `half1` and `half2`: two changes that
/// each build alone and not together.
///
/// In the checkout of main alone it prints a long build log first, and exits
/// with `$MAIN_EXIT` when that is set.
const FAKE_CARGO: &str = r#"#!/bin/sh
echo "$PWD $*" >> "$CLIPPY_LOG"
case "$PWD" in
  */main/yard|*/main/app)
    seq 1 300 | sed 's/^/   Compiling crate-/'
    if [ -n "${MAIN_EXIT:-}" ]; then
      echo "error: failed to create directory: Operation not permitted"
      exit "$MAIN_EXIT"
    fi ;;
esac
if [ -e broken ] || { [ -e half1 ] && [ -e half2 ]; }; then
  echo "error[E0599]: no field \`lane\` on type \`JobSpec\`"
  echo "error: could not compile \`yard\` (lib) due to 1 previous error"
  exit 101
fi
"#;

/// A clone whose `yard/` crate holds the real `migration_checks.rs`, an
/// `app/` crate, and an `origin/main`, with a fake cargo beside it.
struct Clone {
    root: hermetic::TempDir,
    tools: hermetic::TempDir,
}

impl Clone {
    fn new(name: &str) -> Clone {
        let root = hermetic::TempDir::new("merge-recheck", name);
        let tools = hermetic::TempDir::new("merge-recheck-tools", name);
        std::fs::write(tools.join("cargo"), FAKE_CARGO).unwrap();
        std::fs::set_permissions(tools.join("cargo"), Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.join("yard/src/store/migrations")).unwrap();
        std::fs::copy(
            Path::new(CRATE).join("src/store/migration_checks.rs"),
            root.join("yard/src/store/migration_checks.rs"),
        )
        .unwrap();
        write(&root, "yard/src/store/migrations/0001_tickets.sql");
        write(&root, "app/Cargo.toml");
        let clone = Clone { root, tools };
        clone.git(&["init", "-q", "-b", "main"]);
        clone.commit("base");
        clone
    }

    fn git(&self, args: &[&str]) -> String {
        let output = hermetic::command("git")
            .env("PATH", hermetic::path_with(&["git"]))
            .current_dir(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Main gains `main_file` after the branch left it, which gains
    /// `branch_file`; `origin/main` is main. With `merge`, the branch has main
    /// merged in, as the merge step leaves it.
    fn diverge(&self, main_file: &str, branch_file: &str, merge: bool) {
        self.git(&["checkout", "-q", "-b", "pr"]);
        write(&self.root, branch_file);
        self.commit("the branch");
        self.git(&["checkout", "-q", "main"]);
        write(&self.root, main_file);
        let main = self.commit("main moves");
        self.git(&["update-ref", "refs/remotes/origin/main", &main]);
        self.git(&["checkout", "-q", "pr"]);
        if merge {
            self.git(&["merge", "-q", "--no-edit", "refs/remotes/origin/main"]);
        }
    }

    fn run(&self) -> (Output, Vec<String>) {
        self.run_with(&[])
    }

    fn run_with(&self, env: &[(&str, &str)]) -> (Output, Vec<String>) {
        let log = self.tools.join("clippy.log");
        let output = hermetic::command("sh")
            .env("PATH", hermetic::path_with(&["git"]))
            .env("CARGO", self.tools.join("cargo"))
            .env("CLIPPY_LOG", &log)
            .envs(env.iter().copied())
            .arg(Path::new(CRATE).join("scripts/merge-check.sh"))
            .arg(self.root.join("yard"))
            .output()
            .unwrap();
        let ran = std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        (output, ran)
    }
}

fn write(root: &Path, file: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, file).unwrap();
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

#[test]
fn a_head_built_on_main_as_it_is_runs_no_clippy() {
    let clone = Clone::new("unmoved");
    let main = clone.git(&["rev-parse", "HEAD"]);
    clone.git(&["update-ref", "refs/remotes/origin/main", &main]);
    write(&clone.root, "yard/feature");
    clone.commit("the branch");

    let (output, ran) = clone.run();

    assert!(output.status.success(), "{}", text(&output));
    assert!(ran.is_empty(), "{ran:?}");
}

#[test]
fn a_moved_main_whose_merge_passes_clippy_passes_and_lints_a_changed_app() {
    let clone = Clone::new("passes");
    clone.diverge("yard/other", "app/src.rs", true);

    let (output, ran) = clone.run();

    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(ran.len(), 2, "{ran:?}");
    assert!(
        ran[0].contains("/yard clippy --locked --all-targets -- -D warnings"),
        "{ran:?}"
    );
    assert!(
        ran[1].contains("/app clippy --locked --all-targets -- -D warnings"),
        "{ran:?}"
    );
}

#[test]
fn a_moved_main_whose_merge_fails_clippy_fails_with_the_compiler_output() {
    let clone = Clone::new("fails");
    clone.diverge("yard/half2", "yard/half1", true);

    let (output, ran) = clone.run();

    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let text = text(&output);
    assert!(text.contains("error[E0599]: no field `lane`"), "{text}");
    assert!(text.contains("the merge does not build"), "{text}");
    // Once on the merge, once on main alone, whose checkout is gone after.
    assert_eq!(ran.len(), 2, "{ran:?}");
    assert_eq!(clone.git(&["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_clippy_failure_main_has_too_is_main_s_and_passes() {
    let clone = Clone::new("red-main");
    clone.diverge("yard/broken", "yard/feature", true);

    let (output, ran) = clone.run();

    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("the failure is main's"),
        "{}",
        text(&output)
    );
    assert_eq!(ran.len(), 2, "{ran:?}");
}

#[test]
fn a_head_that_already_merged_main_runs_no_clippy() {
    let clone = Clone::new("pushed-merge");
    clone.diverge("yard/other", "yard/feature", true);
    // The merge is the PR head itself, pushed: not one made at this step.
    let head = clone.git(&["rev-parse", "HEAD"]);
    clone.git(&["update-ref", "refs/remotes/origin/pr", &head]);

    let (output, ran) = clone.run();

    assert!(output.status.success(), "{}", text(&output));
    assert!(ran.is_empty(), "{ran:?}");
}

#[test]
fn the_compiler_errors_of_the_merge_are_the_last_lines_after_a_long_main_build() {
    let clone = Clone::new("long-main");
    clone.diverge("yard/half2", "yard/half1", true);

    let (output, _) = clone.run();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let last: Vec<&str> = stdout.lines().rev().take(200).collect();
    assert!(
        last.iter().any(|line| line.contains("error[E0599]")),
        "{stdout}"
    );
    assert!(!stdout.contains("crate-300"), "{stdout}");
}

#[test]
fn a_crate_main_does_not_have_that_fails_clippy_holds_the_merge() {
    let clone = Clone::new("new-app");
    clone.git(&["rm", "-q", "-r", "app"]);
    clone.commit("main has no app");
    clone.diverge("yard/other", "app/broken", false);
    write(&clone.root, "app/Cargo.toml");
    clone.commit("the app is new");
    clone.git(&["merge", "-q", "--no-edit", "refs/remotes/origin/main"]);

    let (output, ran) = clone.run();

    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("main has no crate in app"),
        "{}",
        text(&output)
    );
    // Both crates on the merge; main alone is not run for the new one.
    assert_eq!(ran.len(), 2, "{ran:?}");
}

#[test]
fn a_main_only_cargo_that_does_not_run_to_a_result_holds_the_merge() {
    let clone = Clone::new("main-dies");
    clone.diverge("yard/half2", "yard/half1", true);

    let (output, ran) = clone.run_with(&[("MAIN_EXIT", "2")]);

    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("did not run to a result (exit 2)"),
        "{}",
        text(&output)
    );
    assert_eq!(ran.len(), 2, "{ran:?}");
}

#[test]
fn a_main_only_cargo_that_fails_with_101_but_compiled_nothing_holds_the_merge() {
    let clone = Clone::new("main-env-101");
    clone.diverge("yard/half2", "yard/half1", true);

    let (output, ran) = clone.run_with(&[("MAIN_EXIT", "101")]);

    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("did not run to a result (exit 101)"),
        "{}",
        text(&output)
    );
    assert_eq!(ran.len(), 2, "{ran:?}");
}
