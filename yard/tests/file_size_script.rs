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
        self.run_env(&[])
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

    fn run_env(&self, env: &[(&str, &str)]) -> (bool, String) {
        let mut command = hermetic::command("bash");
        command
            .arg(Path::new(CRATE).join("scripts/file-size.sh"))
            .arg(&self.0);
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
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
#[ignore = "file-size is non-blocking until the split tickets merge; remove this ignore then"]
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

/// A base commit holding an over-ceiling file, then a change to `touch`.
fn grown_since_base(name: &str, touch: &str) -> Repo {
    let repo = Repo::new(name);
    repo.file("yard/src/big.rs", 1601, true)
        .file("yard/src/other.rs", 10, true)
        .ceilings("1600 yard/src/big.rs\n");
    repo.commit("base");
    repo.file(touch, 20, true);
    repo.commit("change");
    repo
}

#[test]
fn on_a_pr_a_file_the_change_did_not_touch_never_fails() {
    let repo = grown_since_base("pr-untouched", "yard/src/other.rs");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")]);
    assert!(ok, "{text}");
    assert!(text.contains("warn yard/src/big.rs"), "{text}");
}

#[test]
fn on_a_pr_a_touched_file_past_its_ceiling_fails_saying_to_raise_it() {
    let repo = Repo::new("pr-touched");
    repo.file("yard/src/big.rs", 1600, true)
        .ceilings("1600 yard/src/big.rs\n");
    repo.commit("base");
    repo.file("yard/src/big.rs", 1601, true);
    repo.commit("grow");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")]);
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs")
            && text.contains("raise the ceiling with a reason in this PR"),
        "{text}"
    );
}

#[test]
fn on_a_pr_a_touched_file_grown_past_3000_lines_says_to_split_it_or_ask() {
    // t-702: yard raises no file over 3,000 lines, so its fix job is told
    // to split it or ask.
    let repo = Repo::new("pr-past-stop");
    repo.file("yard/src/big.rs", 2900, true)
        .ceilings("2900 yard/src/big.rs\n");
    repo.commit("base");
    repo.file("yard/src/big.rs", 3100, true);
    repo.commit("grow");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")]);
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs: 3100 lines")
            && text.contains("over 3000 lines, so yard does not raise it: split it, or ask"),
        "{text}"
    );
}

#[test]
fn on_main_a_file_past_its_ceiling_only_warns() {
    let repo = grown_since_base("main-warn", "yard/src/other.rs");
    let (ok, text) = repo.run_env(&[("GITHUB_EVENT_NAME", "push")]);
    assert!(ok, "{text}");
    assert!(
        text.contains("warn yard/src/big.rs: 1601 lines, past its ceiling"),
        "{text}"
    );
    assert!(text.contains("0 failed"), "{text}");
}

/// Main grows `big.rs` past its ceiling of 1600 to 1700; a PR branches from
/// there and sets it to `pr_lines`; main then moves on, so the base is not
/// the PR's parent. Judged with FILE_SIZE_BASE=base.
fn main_grew_before_the_pr(name: &str, pr_lines: usize) -> (bool, String) {
    let repo = Repo::new(name);
    repo.file("yard/src/big.rs", 1600, true)
        .file("yard/src/other.rs", 10, true)
        .ceilings("1600 yard/src/big.rs\n");
    repo.commit("start");
    repo.file("yard/src/big.rs", 1700, true);
    repo.commit("main grows big.rs");
    git(&repo.0, &["branch", "base"]);
    git(&repo.0, &["checkout", "-q", "-b", "pr"]);
    repo.file("yard/src/big.rs", pr_lines, true);
    repo.commit("pr");
    git(&repo.0, &["checkout", "-q", "base"]);
    repo.file("yard/src/other.rs", 20, true);
    repo.commit("main moves on");
    git(&repo.0, &["checkout", "-q", "pr"]);
    repo.run_env(&[("FILE_SIZE_BASE", "base")])
}

#[test]
fn on_a_pr_a_touched_file_growing_past_its_merge_base_size_fails() {
    let (ok, text) = main_grew_before_the_pr("pr-past-mb", 1703);
    assert!(!ok, "{text}");
    assert!(
        text.contains(
            "FAIL yard/src/big.rs: 1703 lines, grew past max(its limit of 1600, its 1700 lines at the merge-base)"
        ),
        "{text}"
    );
}

#[test]
fn on_a_pr_a_touched_file_within_its_merge_base_size_passes() {
    let (ok, text) = main_grew_before_the_pr("pr-within-mb", 1690);
    assert!(ok, "{text}");
    assert!(
        text.contains("warn yard/src/big.rs: 1690 lines, past its ceiling of 1600"),
        "{text}"
    );
    assert!(text.contains("0 failed"), "{text}");
}

#[test]
fn with_several_lines_for_one_path_the_largest_ceiling_wins() {
    // The larger line first, then a smaller one: the last line does not win.
    let repo = Repo::new("dup-largest");
    repo.file("yard/src/big.rs", 1650, true)
        .ceilings("1700 yard/src/big.rs\n1600 yard/src/big.rs\n");
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");

    let repo = Repo::new("dup-largest-past");
    repo.file("yard/src/big.rs", 1701, true)
        .ceilings("1600 yard/src/big.rs\n1700 yard/src/big.rs\n");
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs: 1701 lines, past its ceiling of 1700"),
        "{text}"
    );
}

/// Two branches from one start: `one` raises a.rs's line, main raises both
/// a.rs's (to a smaller value) and b.rs's adjacent line, each raise under its
/// own `# reason` line. Returns the repo and
/// whether `git merge one` into main succeeded.
fn raise_on_two_branches(name: &str, with_attributes: bool) -> (Repo, bool) {
    let repo = Repo::new(name);
    if with_attributes {
        let attributes = Path::new(CRATE).parent().unwrap().join(".gitattributes");
        std::fs::copy(attributes, repo.0.join(".gitattributes")).unwrap();
    }
    repo.file("yard/src/a.rs", 1600, true)
        .file("yard/src/b.rs", 1600, true)
        .ceilings("# header\n1600 yard/src/a.rs\n1600 yard/src/b.rs\n");
    repo.commit("start");
    git(&repo.0, &["branch", "-M", "main"]);
    git(&repo.0, &["checkout", "-q", "-b", "one"]);
    repo.file("yard/src/a.rs", 1650, true)
        .ceilings("# header\n# one grew a\n1650 yard/src/a.rs\n1600 yard/src/b.rs\n");
    repo.commit("one raises a");
    git(&repo.0, &["checkout", "-q", "main"]);
    repo.file("yard/src/b.rs", 1700, true).ceilings(
        "# header\n# main grew a\n1620 yard/src/a.rs\n# main grew b\n1700 yard/src/b.rs\n",
    );
    repo.commit("main raises a and b");
    let merged = hermetic::command("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "merge",
            "-q",
            "--no-edit",
            "one",
        ])
        .current_dir(&repo.0)
        .output()
        .unwrap();
    (repo, merged.status.success())
}

/// The repo's own .gitattributes merges the ceilings file by union (t-684):
/// two branches that raise adjacent lines, or the same line, merge cleanly,
/// and the script takes the larger of the duplicate lines.
#[test]
fn two_branches_raising_ceilings_merge_without_conflict() {
    // Without the attribute the same two branches conflict.
    let (_plain, ok) = raise_on_two_branches("plain-merge", false);
    assert!(!ok, "expected a conflict without merge=union");

    let (repo, ok) = raise_on_two_branches("union-merge", true);
    assert!(ok, "the ceilings file did not merge by union");
    let path = repo.0.join("yard/scripts/file-size-ceilings.txt");
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("<<<<<<<"), "{text}");
    // Both sides' entries and each entry's reason line are kept.
    for line in [
        "# main grew a\n1620 yard/src/a.rs",
        "# one grew a\n1650 yard/src/a.rs",
        "# main grew b\n1700 yard/src/b.rs",
    ] {
        assert!(text.contains(line), "{line} missing: {text}");
    }
    // a.rs has 1650 lines: over main's 1620, so it passes only because the
    // check uses the higher ceiling, 1650.
    let (ok, text) = repo.run();
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");
    // One line more and it fails against 1650, not 1620.
    repo.file("yard/src/a.rs", 1651, true);
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/a.rs: 1651 lines, past its ceiling of 1650"),
        "{text}"
    );
}

#[test]
fn on_a_pr_raising_a_ceiling_with_no_new_reason_fails() {
    let repo = Repo::new("raise-no-reason");
    repo.file("yard/src/big.rs", 1600, true)
        .ceilings("# old reason\n1600 yard/src/big.rs\n");
    repo.commit("base");
    repo.file("yard/src/big.rs", 1650, true)
        .ceilings("# old reason\n1650 yard/src/big.rs\n");
    repo.commit("raise");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")]);
    assert!(!ok, "a raise under an unchanged reason must fail: {text}");
}

/// A base commit with big.rs at `base_lines` under `base_ceilings`, then a PR
/// commit setting big.rs to `pr_lines` (unchanged when equal) and the ceilings
/// file to `pr_ceilings`. Judged with FILE_SIZE_BASE=HEAD~1.
fn ceilings_change(
    name: &str,
    base_lines: usize,
    base_ceilings: &str,
    pr_lines: usize,
    pr_ceilings: &str,
) -> (bool, String) {
    let repo = Repo::new(name);
    repo.file("yard/src/big.rs", base_lines, true)
        .file("yard/src/other.rs", 10, true)
        .ceilings(base_ceilings);
    repo.commit("base");
    if pr_lines != base_lines {
        repo.file("yard/src/big.rs", pr_lines, true);
    }
    repo.ceilings(pr_ceilings);
    repo.commit("pr");
    repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")])
}

#[test]
fn on_a_pr_raising_a_ceiling_under_a_new_reason_passes() {
    let (ok, text) = ceilings_change(
        "raise-new-reason",
        1600,
        "# old reason\n1600 yard/src/big.rs\n",
        1650,
        "# grew for the settings screen\n1650 yard/src/big.rs\n",
    );
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");
}

#[test]
fn on_a_pr_raising_a_ceiling_says_to_write_why() {
    let (ok, text) = ceilings_change(
        "raise-no-reason-text",
        1600,
        "1600 yard/src/big.rs\n",
        1650,
        "1650 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs: its entry in yard/scripts/file-size-ceilings.txt was raised from 1600 to 1650 with no new reason; write why this PR raised it"),
        "{text}"
    );
}

#[test]
fn a_ceilings_only_pr_may_raise_an_unchanged_file_to_its_size_with_a_reason() {
    let (ok, text) = ceilings_change(
        "raise-only-to-size",
        1700,
        "1600 yard/src/big.rs\n",
        1700,
        "# main grew it in a merge race\n1700 yard/src/big.rs\n",
    );
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");
}

#[test]
fn raising_a_ceiling_above_the_file_size_fails_in_every_pr() {
    // A ceilings-only PR, the file unchanged.
    let (ok, text) = ceilings_change(
        "raise-only-headroom",
        1700,
        "1600 yard/src/big.rs\n",
        1700,
        "# headroom\n2000 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("was raised from 1600 to 2000, above its 1700 lines"),
        "{text}"
    );
    // A PR that also grows the file.
    let (ok, text) = ceilings_change(
        "raise-grow-headroom",
        1600,
        "1600 yard/src/big.rs\n",
        1650,
        "# grew\n1700 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(text.contains("above its 1650 lines"), "{text}");
}

#[test]
fn on_a_pr_lowering_or_deleting_an_unchanged_file_entry_fails() {
    let (ok, text) = ceilings_change(
        "lower-other",
        1600,
        "1700 yard/src/big.rs\n",
        1600,
        "1650 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("was lowered from 1700 to 1650, but this PR did not change the file"),
        "{text}"
    );

    let (ok, text) = ceilings_change("delete-other", 1400, "1700 yard/src/big.rs\n", 1400, "");
    assert!(!ok, "{text}");
    assert!(
        text.contains("of 1700 was deleted, but this PR did not change the file"),
        "{text}"
    );
}

#[test]
fn on_a_pr_deleting_an_entry_for_a_path_no_longer_counted_passes() {
    let (ok, text) = ceilings_change(
        "delete-gone",
        1600,
        "1600 yard/src/big.rs\n1600 yard/src/gone.rs\n",
        1600,
        "1600 yard/src/big.rs\n",
    );
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");
}

#[test]
fn on_a_pr_a_changed_file_entry_may_be_lowered_to_its_size_and_no_lower() {
    let (ok, text) = ceilings_change(
        "lower-own-ok",
        1700,
        "1700 yard/src/big.rs\n",
        1600,
        "1600 yard/src/big.rs\n",
    );
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");

    let (ok, text) = ceilings_change(
        "lower-own-under",
        1700,
        "1700 yard/src/big.rs\n",
        1600,
        "1550 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("was lowered from 1700 to 1550, under its 1600 lines"),
        "{text}"
    );
}

#[test]
fn on_a_pr_a_changed_file_entry_may_be_deleted_only_at_or_under_the_fail_line() {
    let (ok, text) = ceilings_change("delete-own-ok", 1700, "1700 yard/src/big.rs\n", 1500, "");
    assert!(ok, "{text}");
    assert!(text.contains("0 failed"), "{text}");

    let (ok, text) = ceilings_change("delete-own-over", 1700, "1700 yard/src/big.rs\n", 1600, "");
    assert!(!ok, "{text}");
    assert!(
        text.contains("of 1700 was deleted, but the file has 1600 lines, over 1500"),
        "{text}"
    );
}

#[test]
fn a_file_regrowing_past_the_fail_line_under_a_low_entry_says_to_raise_it() {
    let repo = Repo::new("regrow");
    repo.file("yard/src/big.rs", 1501, true)
        .ceilings("1400 yard/src/big.rs\n");
    let (ok, text) = repo.run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("FAIL yard/src/big.rs: 1501 lines, over 1500; split it, or raise its existing ceiling of 1400"),
        "{text}"
    );
    assert!(!text.contains("add a ceiling"), "{text}");
}

#[test]
fn on_main_files_over_their_ceiling_get_one_warning_annotation() {
    let repo = Repo::new("main-annotation");
    repo.file("yard/src/big.rs", 1601, true)
        .file("yard/src/new.rs", 1502, true)
        .file("yard/src/ok.rs", 10, true)
        .ceilings("1600 yard/src/big.rs\n");
    repo.commit("main");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_MODE", "main")]);
    assert!(ok, "{text}");
    let notes: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("::warning"))
        .collect();
    assert_eq!(
        notes,
        [
            "::warning title=file-size::2 files over their ceiling on main: yard/src/big.rs (1601 > 1600), yard/src/new.rs (1502 > 1500)"
        ],
        "{text}"
    );

    let repo = Repo::new("main-no-annotation");
    repo.file("yard/src/ok.rs", 10, true).ceilings("");
    repo.commit("main");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_MODE", "main")]);
    assert!(ok, "{text}");
    assert!(!text.contains("::warning"), "{text}");
}

#[test]
fn on_a_pr_dropping_a_smaller_duplicate_entry_of_an_unchanged_file_fails() {
    let (ok, text) = ceilings_change(
        "drop-duplicate",
        1700,
        "1600 yard/src/big.rs\n1700 yard/src/big.rs\n",
        1700,
        "1700 yard/src/big.rs\n",
    );
    assert!(!ok, "{text}");
    assert!(text.contains("did not change the file"), "{text}");
}

#[test]
fn a_bare_hash_line_is_not_a_reason() {
    for (name, bare) in [("bare-hash", "#"), ("bare-hash-space", "#  ")] {
        let (ok, text) = ceilings_change(
            name,
            1600,
            "1600 yard/src/big.rs\n",
            1650,
            &format!("{bare}\n1650 yard/src/big.rs\n"),
        );
        assert!(!ok, "{text}");
        assert!(text.contains("with no new reason"), "{text}");
    }
}

#[test]
fn a_pr_with_no_counted_files_still_has_its_ceiling_entries_checked() {
    let repo = Repo::new("no-counted");
    repo.file("yard/src/data.txt", 10, true)
        .ceilings("1600 yard/src/big.rs\n");
    repo.commit("base");
    repo.ceilings("# a reason\n1900 yard/src/big.rs\n");
    repo.commit("pr");
    let (ok, text) = repo.run_env(&[("FILE_SIZE_BASE", "HEAD~1")]);
    assert!(!ok, "{text}");
    assert!(text.contains("was raised from 1600 to 1900"), "{text}");
}
