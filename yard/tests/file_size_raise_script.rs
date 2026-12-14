//! `scripts/file-size-raise.sh`, yard's own ceiling raise (t-702): when the
//! ratchet's only failures are files that grew, within the 3,000-line stop,
//! it raises each one's entry to its size under a new reason line; otherwise
//! it leaves the ceilings file as it was.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const CEILINGS: &str = "yard/scripts/file-size-ceilings.txt";

fn git(root: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A scratch git repo: a base commit, then a change on top. Removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Repo {
        let root = hermetic::temp_path(&format!("file-size-raise-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        Repo(root)
    }

    fn file(&self, path: &str, lines: usize) -> &Repo {
        let full = self.0.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, "x\n".repeat(lines)).unwrap();
        git(&self.0, &["add", path]);
        self
    }

    fn ceilings(&self, text: &str) -> &Repo {
        let full = self.0.join(CEILINGS);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
        self
    }

    fn read_ceilings(&self) -> String {
        std::fs::read_to_string(self.0.join(CEILINGS)).unwrap()
    }

    fn commit(&self, message: &str) {
        git(&self.0, &["add", "-A"]);
        git(
            &self.0,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "-m",
                message,
            ],
        );
    }

    /// Runs the raise for t-9, judged against the base commit.
    fn raise(&self) -> (bool, String) {
        let output = hermetic::command("bash")
            .arg(Path::new(CRATE).join("scripts/file-size-raise.sh"))
            .arg("t-9")
            .arg(&self.0)
            .env("FILE_SIZE_BASE", "HEAD~1")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    }

    /// The paths `git status` shows changed.
    fn changed(&self) -> Vec<String> {
        let output = hermetic::command("git")
            .args(["status", "--porcelain"])
            .current_dir(&self.0)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line[3..].to_string())
            .collect()
    }

    /// Runs the ratchet itself on the tree as it stands.
    fn ratchet(&self) -> (bool, String) {
        let output = hermetic::command("bash")
            .arg(Path::new(CRATE).join("scripts/file-size.sh"))
            .arg(&self.0)
            .env("FILE_SIZE_BASE", "HEAD~1")
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// big.rs at `base_lines` under `ceilings`, grown to `pr_lines` in a commit
/// that leaves the ceilings file alone.
fn grown(name: &str, ceilings: &str, base_lines: usize, pr_lines: usize) -> Repo {
    let repo = Repo::new(name);
    repo.file("yard/src/big.rs", base_lines)
        .file("yard/src/other.rs", 10)
        .ceilings(ceilings);
    repo.commit("base");
    repo.file("yard/src/big.rs", pr_lines);
    repo.commit("grow");
    repo
}

#[test]
fn a_growth_past_a_ceiling_is_raised_to_the_size_under_a_new_reason() {
    let repo = grown(
        "1600-1700",
        "# head\n# t-1: old reason\n1600 yard/src/big.rs\n",
        1600,
        1700,
    );
    assert!(!repo.ratchet().0, "the growth must fail before the raise");
    let (ok, text) = repo.raise();
    assert!(ok, "{text}");
    assert_eq!(
        repo.read_ceilings(),
        "# head\n# t-1: old reason\n# t-9: grew 1600 -> 1700 lines\n1700 yard/src/big.rs\n"
    );
    let (ok, text) = repo.ratchet();
    assert!(ok, "the raised tree must pass: {text}");
}

#[test]
fn the_raise_on_a_real_tree_changes_the_ceilings_file_alone_and_its_commit_passes() {
    let repo = grown("real-path", "# head\n1600 yard/src/big.rs\n", 1600, 1700);
    assert!(repo.changed().is_empty());
    let (ok, text) = repo.raise();
    assert!(ok, "{text}");
    // The one change the conductor may commit is the ceilings file.
    assert_eq!(repo.changed(), [CEILINGS]);
    repo.commit("t-9: raise the file-size ceilings");
    assert!(repo.changed().is_empty());
    let (ok, text) = repo.ratchet();
    assert!(ok, "the committed tree must pass: {text}");
    let shown = hermetic::command("git")
        .args(["show", "--stat", "--format=", "HEAD"])
        .current_dir(&repo.0)
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&shown.stdout);
    assert!(
        shown.contains("file-size-ceilings.txt") && !shown.contains("big.rs"),
        "{shown}"
    );
}

#[test]
fn a_file_crossing_the_fail_line_in_this_change_gets_an_entry() {
    let repo = grown("cross", "# head\n", 1400, 1600);
    let (ok, text) = repo.raise();
    assert!(ok, "{text}");
    assert_eq!(
        repo.read_ceilings(),
        "# head\n# t-9: grew 1400 -> 1600 lines\n1600 yard/src/big.rs\n"
    );
}

#[test]
fn with_duplicate_entries_only_the_largest_is_replaced() {
    let repo = grown(
        "dup",
        "# a\n1650 yard/src/big.rs\n# b\n1600 yard/src/big.rs\n",
        1600,
        1700,
    );
    let (ok, text) = repo.raise();
    assert!(ok, "{text}");
    assert_eq!(
        repo.read_ceilings(),
        "# a\n# t-9: grew 1650 -> 1700 lines\n1700 yard/src/big.rs\n# b\n1600 yard/src/big.rs\n"
    );
}

#[test]
fn a_growth_past_3000_lines_is_not_raised() {
    let before = "# t-1: old reason\n2900 yard/src/big.rs\n";
    let repo = grown("2900-3100", before, 2900, 3100);
    let (ok, text) = repo.raise();
    assert!(!ok, "{text}");
    assert!(text.contains("over 3000; split it, or ask"), "{text}");
    assert_eq!(repo.read_ceilings(), before);
}

#[test]
fn an_unentered_file_already_over_the_fail_line_is_not_raised() {
    let repo = grown("no-entry", "# head\n", 1600, 1700);
    let (ok, text) = repo.raise();
    assert!(!ok, "{text}");
    assert_eq!(repo.read_ceilings(), "# head\n");
}

#[test]
fn an_entry_failure_is_not_raised() {
    // The change raised big.rs's entry above its size: the ratchet fails on
    // the entry, which no raise mends.
    let repo = Repo::new("entry");
    repo.file("yard/src/big.rs", 1600)
        .ceilings("# t-1\n1600 yard/src/big.rs\n");
    repo.commit("base");
    repo.ceilings("# t-2\n1800 yard/src/big.rs\n");
    repo.commit("raise too far");
    let (ok, text) = repo.raise();
    assert!(!ok, "{text}");
    assert!(text.contains("not a file's growth"), "{text}");
    assert_eq!(repo.read_ceilings(), "# t-2\n1800 yard/src/big.rs\n");
}

#[test]
fn a_passing_tree_has_nothing_to_raise() {
    let repo = grown("pass", "# t-1\n1700 yard/src/big.rs\n", 1600, 1650);
    let (ok, text) = repo.raise();
    assert!(!ok, "{text}");
    assert!(text.contains("nothing to raise"), "{text}");
    assert_eq!(repo.read_ceilings(), "# t-1\n1700 yard/src/big.rs\n");
}
