//! `scripts/file-size.sh`, the file-size ratchet (t-549): a counted file over
//! 1,500 lines fails unless its ceiling in `scripts/file-size-ceilings.txt`
//! covers it, and a file with a ceiling fails only when it grows past it.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn script(root: &Path) -> Output {
    hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/file-size.sh"))
        .arg(root)
        .output()
        .unwrap()
}

fn git(root: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A scratch git repo. Removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Repo {
        let root = hermetic::temp_path(&format!("file-size-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        Repo(root)
    }

    /// Writes `path` with `lines` lines; tracks it when `track`.
    fn file(&self, path: &str, lines: usize, track: bool) -> &Repo {
        let full = self.0.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, "x\n".repeat(lines)).unwrap();
        if track {
            git(&self.0, &["add", path]);
        }
        self
    }

    fn ceilings(&self, text: &str) -> &Repo {
        let full = self.0.join("yard/scripts/file-size-ceilings.txt");
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
        self
    }

    fn run(&self) -> (bool, String) {
        let output = script(&self.0);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn this_tree_passes() {
    let root = Path::new(CRATE).parent().unwrap();
    let output = script(root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
}

#[test]
fn a_file_growing_past_its_ceiling_fails_naming_it() {
    let repo = Repo::new("grow");
    repo.file("yard/src/big.rs", 1601, true)
        .ceilings("# comment\n\n1600 yard/src/big.rs\n");
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs: 1601 lines, past its ceiling of 1600"),
        "{text}"
    );
}

#[test]
fn a_file_at_or_under_its_ceiling_passes() {
    let repo = Repo::new("shrink");
    repo.file("yard/src/at.rs", 1600, true)
        .file("app/src/under.rs", 1550, true)
        .ceilings("1600 yard/src/at.rs\n1700 app/src/under.rs\n");
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");
}

#[test]
fn a_file_over_the_fail_line_with_no_ceiling_fails() {
    let repo = Repo::new("new-big");
    repo.file("app/src/new.js", 1501, true).ceilings("");
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL app/src/new.js: 1501 lines, over 1500"),
        "{text}"
    );
}

#[test]
fn a_file_between_warn_and_fail_warns_and_may_grow_to_the_fail_line() {
    let repo = Repo::new("warn");
    // A low ceiling does not hold a file under the fail line.
    repo.file("yard/docs/notes.md", 1500, true)
        .file("yard/src/small.rs", 800, true)
        .ceilings("900 yard/docs/notes.md\n");
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(
        text.contains("warn yard/docs/notes.md: 1500 lines, over 800"),
        "{text}"
    );
    assert!(!text.contains("small.rs"), "{text}");
}

#[test]
fn untracked_fixtures_vendored_and_other_files_are_not_counted() {
    let repo = Repo::new("skip");
    repo.file("yard/src/untracked.rs", 2000, false)
        .file("yard/console/fixtures/big.js", 2000, true)
        .file("app/vendor/lib/big.rs", 2000, true)
        .file("yard/console/lib.min.js", 2000, true)
        .file("yard/src/data.txt", 2000, true)
        .file("other/big.rs", 2000, true)
        .ceilings("");
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(
        text.contains("0 files counted") || text.contains("no files counted"),
        "{text}"
    );
}

#[test]
fn a_ceiling_for_a_file_no_longer_counted_is_noted_not_failed() {
    let repo = Repo::new("stale");
    repo.file("yard/src/a.rs", 10, true)
        .ceilings("1600 yard/src/gone.rs\n");
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(text.contains("note yard/src/gone.rs"), "{text}");
}

#[test]
fn a_malformed_ceiling_line_fails() {
    let repo = Repo::new("malformed");
    repo.file("yard/src/a.rs", 10, true)
        .ceilings("yard/src/a.rs\n");
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(text.contains("not `<ceiling> <path>`"), "{text}");
}
