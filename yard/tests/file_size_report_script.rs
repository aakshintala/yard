//! `scripts/file-size-report.sh` (t-1054): the list the daily split review
//! reads. pipeline.md section 5, "File size never gates", owns the rule: every
//! `.rs`, `.js` and `.md` file of `yard/` and `app/` over 800 lines, minus the
//! exclusions, as `lines commits path`, by lines x commits on main in the last
//! 7 days, then by lines, then by path.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn git(root: &Path, date: Option<&str>, args: &[&str]) -> String {
    let mut command = hermetic::command(hermetic::git());
    command.current_dir(root).args(args);
    if let Some(date) = date {
        command
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Writes `path` with `lines` lines, the first saying `tag` so each commit
/// changes it.
fn write(root: &Path, path: &str, lines: usize, tag: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = format!("// {tag}\n{}", "x\n".repeat(lines - 1));
    std::fs::write(path, body).unwrap();
}

/// Commits every file as it stands, dated `date` when given (git's
/// `<seconds> +0000`), and returns the commit.
fn commit(root: &Path, date: Option<&str>, message: &str) -> String {
    git(root, None, &["add", "-A"]);
    git(root, date, &["commit", "-q", "-m", message]);
    git(root, None, &["rev-parse", "HEAD"])
}

/// Files that are never listed, whatever their size or churn.
const EXCLUDED: [&str; 6] = [
    "yard/tests/fixtures/big.rs",
    "app/vendor/lib.js",
    "yard/console/node_modules/dep/index.js",
    "yard/console/bundle.min.js",
    "app/screens/channel.txt",
    "yard/notes.txt",
];

/// The files a change touches in the window, and how many lines each holds.
const BUSY: [(&str, usize); 5] = [
    ("app/src/ui.js", 850),
    ("yard/src/big.rs", 900),
    ("yard/docs/design/doc.md", 1000),
    ("yard/src/b.rs", 900),
    ("yard/src/a.rs", 900),
];

/// A clone on branch `pr`, a month of history on `main`: every file lands a
/// month ago; in the window `ui.js` changes 3 times, `big.rs` twice, and
/// `doc.md`, `a.rs`, `b.rs`, the excluded files and an 800-line file once;
/// `quiet.rs` and `quiet2.rs` only on `pr`. Returns the clone and main's
/// commits in the window, oldest first.
fn clone(name: &str) -> (hermetic::TempDir, Vec<String>) {
    let root = hermetic::TempDir::new("file-size-report", name);
    git(&root, None, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(root.join("yard/scripts")).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("scripts/file-size-report.sh"),
        root.join("yard/scripts/file-size-report.sh"),
    )
    .unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let old = format!("{} +0000", now - 30 * 24 * 3600);
    let all = BUSY
        .iter()
        .copied()
        .chain([("yard/src/quiet.rs", 1200), ("yard/src/quiet2.rs", 950)])
        .chain([("app/src/edge.rs", 800), ("yard/src/small.rs", 10)])
        .chain(EXCLUDED.iter().map(|path| (*path, 2000)));
    for (path, lines) in all {
        write(&root, path, lines, "old");
    }
    commit(&root, Some(&old), "a month ago");
    let mut window = Vec::new();
    for (path, lines) in BUSY.iter().copied().chain([("app/src/edge.rs", 800)]) {
        write(&root, path, lines, "c1");
    }
    for path in EXCLUDED {
        write(&root, path, 2000, "c1");
    }
    window.push(commit(&root, None, "one"));
    write(&root, "app/src/ui.js", 850, "c2");
    write(&root, "yard/src/big.rs", 900, "c2");
    window.push(commit(&root, None, "two"));
    write(&root, "app/src/ui.js", 850, "c3");
    window.push(commit(&root, None, "three"));
    git(&root, None, &["checkout", "-q", "-b", "pr"]);
    write(&root, "yard/src/quiet.rs", 1200, "pr");
    write(&root, "yard/src/quiet2.rs", 950, "pr");
    commit(&root, None, "on the branch alone");
    (root, window)
}

fn report(root: &Path, args: &[&str]) -> String {
    let output = hermetic::command("bash")
        .env("PATH", hermetic::path_with(&["git"]))
        .current_dir(root.join("yard"))
        .arg(root.join("yard/scripts/file-size-report.sh"))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn lists_big_files_by_lines_times_commits_then_quiet_ones_by_lines() {
    let (root, _) = clone("order");
    assert_eq!(
        report(&root, &[]),
        "850 3 app/src/ui.js\n\
         900 2 yard/src/big.rs\n\
         1000 1 yard/docs/design/doc.md\n\
         900 1 yard/src/a.rs\n\
         900 1 yard/src/b.rs\n\
         1200 0 yard/src/quiet.rs\n\
         950 0 yard/src/quiet2.rs\n"
    );
}

#[test]
fn counts_commits_on_origin_main_when_the_clone_has_it() {
    let (root, window) = clone("origin");
    git(
        &root,
        None,
        &["update-ref", "refs/remotes/origin/main", &window[0]],
    );
    assert_eq!(
        report(&root, &[]),
        "1000 1 yard/docs/design/doc.md\n\
         900 1 yard/src/a.rs\n\
         900 1 yard/src/b.rs\n\
         900 1 yard/src/big.rs\n\
         850 1 app/src/ui.js\n\
         1200 0 yard/src/quiet.rs\n\
         950 0 yard/src/quiet2.rs\n"
    );
    assert!(report(&root, &["main"]).starts_with("850 3 app/src/ui.js\n"));
}

#[test]
fn lists_quiet_files_by_lines_when_the_window_has_no_commits() {
    let (root, window) = clone("empty-window");
    let old = format!("{}^", window[0]);
    assert_eq!(
        report(&root, &[&old]),
        "1200 0 yard/src/quiet.rs\n\
         1000 0 yard/docs/design/doc.md\n\
         950 0 yard/src/quiet2.rs\n\
         900 0 yard/src/a.rs\n\
         900 0 yard/src/b.rs\n\
         900 0 yard/src/big.rs\n\
         850 0 app/src/ui.js\n"
    );
}
