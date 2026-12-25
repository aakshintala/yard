//! The Rune bump script (`bump-rune.py`), run on a copy of the app against a Rune repository
//! made here, with a `cargo` on `PATH` that records what it is asked and stands in for the build.
//! No network and no real build.

use std::path::{Path, PathBuf};
use std::process::Command;

fn app_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-bump-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "init.defaultBranch=dev",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn which(program: &str) -> String {
    let out = Command::new("sh")
        .args(["-c", &format!("command -v {program}")])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A Rune repository with two commits on `dev`: the second drops one patch entry, adds another,
/// moves the toolchain, adds a changelog entry and two notes, one with a heading. Returns its path and the two commits.
fn rune(dir: &Path) -> (PathBuf, String, String) {
    let repo = dir.join("rune");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    let manifest = |patches: &str| {
        format!(
            "[workspace]\nmembers = []\n\n[patch.crates-io]\n{patches}\n[profile.dev]\ndebug = false\n"
        )
    };
    write(
        &repo.join("Cargo.toml"),
        &manifest("naga = { path = \"vendor/naga\" }\nwinit = { path = \"vendor/winit\" }\n"),
    );
    write(
        &repo.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.99.1\"\n",
    );
    write(
        &repo.join("CHANGELOG.md"),
        "# Changelog\n\n## dev\n\n- Old entry.\n",
    );
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "First"]);
    let old = git(&repo, &["rev-parse", "HEAD"]);
    write(
        &repo.join("Cargo.toml"),
        &manifest(
            "# naga as published\nnaga = { path = \"vendor/naga\" }\nskrifa = { path = \"vendor/skrifa\" }\n",
        ),
    );
    write(
        &repo.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.100.0\"\n",
    );
    write(
        &repo.join("CHANGELOG.md"),
        "# Changelog\n\n## dev\n\n- Buttons are 2 points taller.\n\n- Old entry.\n",
    );
    write(
        &repo.join("changelog/unreleased/2026-12-09-lists.md"),
        "Lists scroll with momentum.\n",
    );
    write(
        &repo.join("changelog/unreleased/2026-12-10-fields.md"),
        "# Wider fields\n\nText fields fill their row.\n",
    );
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Taller buttons"]);
    let new = git(&repo, &["rev-parse", "HEAD"]);
    (repo, old, new)
}

/// A copy of the app's pin files, pinned to `old` of the Rune at `url`, in a repository of its own.
fn app(dir: &Path, url: &str, old: &str, main_rs: &str) -> PathBuf {
    let app = dir.join("app");
    let mut real = std::fs::read_to_string(app_dir().join("Cargo.toml")).unwrap();
    let (pin_url, pin_rev) = ("https://github.com/anomalyco/rune", pin(&real));
    // The patch table the app held while Rune listed one, before the profiles.
    if !real.contains("[patch.crates-io]") {
        let entry =
            |name: &str| format!("{name} = {{ git = \"{pin_url}\", rev = \"{pin_rev}\" }}\n");
        let table = format!(
            "# Cargo does not inherit a dependency's patches.\n[patch.crates-io]\n{}{}\n",
            entry("winit"),
            entry("naga")
        );
        let at = real.find("# As Rune's own workspace").unwrap();
        real.insert_str(at, &table);
    }
    write(
        &app.join("Cargo.toml"),
        &real.replace(pin_url, url).replace(&pin_rev, old),
    );
    write(&app.join("package-linux-rune-rev"), &format!("{old}\n"));
    write(
        &app.join("rust-toolchain.toml"),
        &std::fs::read_to_string(app_dir().join("rust-toolchain.toml")).unwrap(),
    );
    write(
        &dir.join("yard/rust-toolchain.toml"),
        &std::fs::read_to_string(app_dir().join("../yard/rust-toolchain.toml")).unwrap(),
    );
    write(
        &app.join("screens/home.txt"),
        "home 0 0 390 844\nbutton 10 10 80 32\n",
    );
    write(&app.join("screens/field.txt"), "field 0 0 390 844\n");
    write(&app.join("src/main.rs"), main_rs);
    write(&app.join(".gitignore"), "/target\n/bin\n");
    git(&app, &["init", "-q"]);
    git(&app, &["add", "-A"]);
    git(&app, &["commit", "-q", "-m", "app"]);
    app
}

/// The commit the app's own Cargo.toml pins Rune to.
fn pin(manifest: &str) -> String {
    let at = manifest.find("rev = \"").unwrap() + 7;
    manifest[at..at + 40].to_string()
}

/// A `cargo` that logs its arguments; `test` with UPDATE_SCREENS set rewrites one drawing, and
/// the step named by FAIL_ON (a word of its arguments) fails.
fn fake_cargo(app: &Path) -> PathBuf {
    let bin = app.join("bin");
    let cargo = bin.join("cargo");
    write(
        &cargo,
        r#"#!/bin/sh
echo "$*" >> "$LOG"
case " $* " in *" $FAIL_ON "*) echo "error[E0425]: cannot find function \`old_name\`"; exit 101;; esac
if [ "$1" = test ] && [ -n "$UPDATE_SCREENS" ]; then
  printf 'home 0 0 390 844\nbutton 10 10 80 34\n' > screens/home.txt
fi
if [ "$1" = build ] && [ "$2" = --all-targets ]; then
  mkdir -p target/debug
  printf '#!/bin/sh\necho "start check: $*" >> "$LOG"\n' > target/debug/yard-app
  chmod +x target/debug/yard-app
fi
"#,
    );
    let mut perm = std::fs::metadata(&cargo).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&cargo, perm).unwrap();
    bin
}

struct Run {
    code: Option<i32>,
    stderr: String,
    log: String,
    report: String,
    full: String,
}

/// The exit status of a bump where nothing failed: 0 on a Mac; elsewhere 3, since the iPhone
/// builds were skipped and the bump is not complete.
fn complete_here() -> Option<i32> {
    Some(if cfg!(target_os = "macos") { 0 } else { 3 })
}

fn bump(app: &Path, args: &[&str], fail_on: &str) -> Run {
    let bin = fake_cargo(app);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    bump_with_path(app, args, fail_on, &path)
}

fn bump_with_path(app: &Path, args: &[&str], fail_on: &str, path: &str) -> Run {
    let log = app.join("cargo.log");
    let out = Command::new(which("python3"))
        .arg(app_dir().join("bump-rune.py"))
        .arg("--app")
        .arg(app)
        .args(args)
        .env("PATH", path)
        .env("LOG", &log)
        .env("FAIL_ON", fail_on)
        .env_remove("UPDATE_SCREENS")
        .output()
        .expect("python3 runs");
    Run {
        code: out.status.code(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        log: std::fs::read_to_string(&log).unwrap_or_default(),
        report: std::fs::read_to_string(app.join("target/rune-bump.md")).unwrap_or_default(),
        full: std::fs::read_to_string(app.join("target/rune-bump-full.md")).unwrap_or_default(),
    }
}

#[test]
fn a_bump_moves_the_pin_checks_each_platform_and_reports() {
    let dir = scratch("tip");
    let (repo, old, new) = rune(&dir);
    let url = format!("file://{}", repo.display());
    let app = app(&dir, &url, &old, "fn main() {}\n");
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}\n{}", run.stderr, run.report);

    // The pin, the patch list and the toolchain are Rune's at the tip of dev.
    let manifest = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains(&old), "{manifest}");
    let entry = |name: &str| format!("{name} = {{ git = \"{url}\", rev = \"{new}\" }}\n");
    assert!(manifest.contains(&format!("rune = {{ git = \"{url}\", rev = \"{new}\" }}")));
    assert!(
        manifest.contains(&format!(
            "[patch.crates-io]\n{}{}\n#",
            entry("naga"),
            entry("skrifa")
        )),
        "{manifest}"
    );
    assert!(!manifest.contains("winit ="));
    assert_eq!(
        std::fs::read_to_string(app.join("package-linux-rune-rev")).unwrap(),
        format!("{new}\n")
    );
    // What surrounds the table stays.
    assert!(manifest.contains("# Cargo does not inherit a dependency's patches"));
    assert!(manifest.contains("\n# As Rune's own workspace"));
    let toolchain = std::fs::read_to_string(app.join("rust-toolchain.toml")).unwrap();
    assert!(toolchain.contains("channel = \"1.100.0\""), "{toolchain}");
    assert!(toolchain.contains("# The version Rune's own"));
    let yard = std::fs::read_to_string(dir.join("yard/rust-toolchain.toml")).unwrap();
    assert!(yard.contains("channel = \"1.100.0\""), "{yard}");
    assert!(
        yard.contains("# Follows app/rust-toolchain.toml's"),
        "{yard}"
    );

    // Each platform is built, clippy and the tests run, the tests rewriting moved screens.
    assert!(run.log.contains("build --all-targets\n"), "{}", run.log);
    assert!(run.log.contains("clippy --all-targets -- -D warnings\n"));
    assert!(run.log.contains("test\n"));
    let ios = run.log.contains("build --target aarch64-apple-ios\n")
        && run.log.contains("build --target aarch64-apple-ios-sim\n");
    assert_eq!(ios, cfg!(target_os = "macos"), "{}", run.log);

    let r = &run.report;
    assert!(
        r.contains(&format!("# Rune bump: {} to {}", &old[..12], &new[..12])),
        "{r}"
    );
    if cfg!(target_os = "macos") {
        assert!(r.contains("Every step passed."), "{r}");
    } else {
        // No iPhone build ran, so the report and the exit status do not call the bump complete.
        assert!(!r.contains("Every step passed."), "{r}");
        assert!(r.contains("Incomplete, run it on a Mac: skipped Build for aarch64-apple-ios"));
        assert!(run.stderr.contains("incomplete"), "{}", run.stderr);
    }
    assert!(r.contains("| Clippy | passed |"));
    assert!(r.contains("takes --start-check yet"), "{r}");
    assert!(!run.log.contains("start check"));
    // The rendered screen that moved, and only that one.
    assert!(r.contains("screens/home.txt"));
    assert!(
        r.contains("-button 10 10 80 32\n+button 10 10 80 34"),
        "{r}"
    );
    assert!(!r.contains("screens/field.txt"));
    // The app's side of the bump.
    assert!(
        r.contains("`[patch.crates-io]`: added skrifa; removed winit"),
        "{r}"
    );
    assert!(r.contains("Rust toolchain: 1.99.1 to 1.100.0."));
    // Rune's side: its changelog entries, each note by its title (its first heading, else its
    // path), newest first, and the count of its commits.
    assert!(r.contains("- Buttons are 2 points taller."));
    assert!(!r.contains("- Old entry."));
    assert!(
        r.contains("- Wider fields\n- changelog/unreleased/2026-12-09-lists.md\n"),
        "{r}"
    );
    assert!(!r.contains("Text fields fill their row."), "{r}");
    assert!(!r.contains("Lists scroll with momentum."), "{r}");
    assert!(r.contains("Commits: 1."), "{r}");
    assert!(!r.contains(" Taller buttons\n"), "{r}");
    // The full report holds each note's text and the commits.
    let full = &run.full;
    assert!(
        full.contains("changelog/unreleased/2026-12-09-lists.md\n\nLists scroll with momentum."),
        "{full}"
    );
    assert!(full.contains("Text fields fill their row."), "{full}");
    assert!(full.contains("### Commits (1)"), "{full}");
    assert!(full.contains(" Taller buttons\n"), "{full}");
    assert!(!full.contains("First"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_failed_step_fails_the_run_and_the_report_says_why() {
    let dir = scratch("fail");
    let (repo, old, new) = rune(&dir);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let run = bump(&app, &[&new], "clippy");
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("failed: Clippy"), "{}", run.stderr);
    assert!(run.report.contains("Failed: Clippy."), "{}", run.report);
    assert!(run.report.contains("| Clippy | FAILED |"));
    assert!(run.report.contains("cannot find function `old_name`"));
    // The later steps still run, so one run shows everything the bump broke.
    assert!(run.log.contains("test\n"));

    // After the fix, a second run names the old commit, since Cargo.toml holds the new one.
    let again = bump(&app, &[], "");
    assert_eq!(again.code, Some(2));
    assert!(again.stderr.contains("already"), "{}", again.stderr);
    // A screen staged before the rerun still shows in the report.
    git(&app, &["add", "screens"]);
    let again = bump(&app, &["--from", &old], "");
    assert_eq!(again.code, complete_here(), "{}", again.stderr);
    assert!(again.report.contains("- Buttons are 2 points taller."));
    assert!(
        again
            .report
            .contains("-button 10 10 80 32\n+button 10 10 80 34"),
        "{}",
        again.report
    );
    // The app's side is the first run's: the pin moved from the old commit, not new to new.
    let r = &again.report;
    assert!(
        r.contains(&format!("{} to {}.", &old[..12], &new[..12])),
        "{r}"
    );
    assert!(
        r.contains("`[patch.crates-io]`: added skrifa; removed winit"),
        "{r}"
    );
    assert!(r.contains("Rust toolchain: 1.99.1 to 1.100.0."), "{r}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_start_check_runs_once_the_app_takes_it() {
    let dir = scratch("start");
    let (repo, old, _) = rune(&dir);
    let main = "fn main() { if std::env::args().any(|a| a == \"--start-check\") {} }\n";
    let app = app(&dir, &format!("file://{}", repo.display()), &old, main);
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}", run.stderr);
    if cfg!(target_os = "macos") {
        assert!(
            run.log.contains("start check: --start-check"),
            "{}",
            run.log
        );
        assert!(
            run.report.contains("| Start check | passed |"),
            "{}",
            run.report
        );
    } else {
        assert!(run.report.contains("needs a Mac"), "{}", run.report);
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_manifest_with_two_rune_pins_is_refused_and_left_alone() {
    let dir = scratch("two");
    let (repo, old, new) = rune(&dir);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let path = app.join("Cargo.toml");
    let split = std::fs::read_to_string(&path)
        .unwrap()
        .replacen(&old, &new, 1);
    std::fs::write(&path, &split).unwrap();
    let run = bump(&app, &[], "");
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("one URL and commit"), "{}", run.stderr);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), split);
    assert!(run.log.is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_start_check_is_found_in_any_source_file() {
    let dir = scratch("startmod");
    let (repo, old, _) = rune(&dir);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    write(
        &app.join("src/platform/mac.rs"),
        "pub const FLAG: &str = \"--start-check\";\n",
    );
    let run = bump(&app, &[], "");
    assert!(
        !run.report.contains("takes --start-check yet"),
        "{}",
        run.report
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_failed_host_build_does_not_run_a_stale_start_check() {
    let dir = scratch("stale");
    let (repo, old, _) = rune(&dir);
    let main = "fn main() { if std::env::args().any(|a| a == \"--start-check\") {} }\n";
    let app = app(&dir, &format!("file://{}", repo.display()), &old, main);
    // A binary left by an earlier build.
    let stale = app.join("target/debug/yard-app");
    write(&stale, "#!/bin/sh\necho \"start check: $*\" >> \"$LOG\"\n");
    let mut perm = std::fs::metadata(&stale).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&stale, perm).unwrap();
    let run = bump(&app, &[], "build --all-targets");
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(!run.log.contains("start check"), "{}", run.log);
    assert!(run.report.contains("| Build for this host | FAILED |"));
    assert!(!run.report.contains("| Start check | passed |"));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_missing_cargo_is_a_failed_step_and_the_report_is_written() {
    let dir = scratch("nocargo");
    let (repo, old, _) = rune(&dir);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    // A PATH that holds git and nothing else.
    let bin = dir.join("gitonly");
    write(
        &bin.join("git"),
        &format!("#!/bin/sh\nexec {} \"$@\"\n", which("git")),
    );
    let mut perm = std::fs::metadata(bin.join("git")).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(bin.join("git"), perm).unwrap();
    let run = bump_with_path(&app, &[], "", &bin.display().to_string());
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.report.contains("| Clippy | FAILED |"), "{}", run.report);
    assert!(run.report.contains("could not run cargo"), "{}", run.report);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_merge_commit_in_rune_is_in_the_commit_summary() {
    let dir = scratch("merge");
    let (repo, old, _) = rune(&dir);
    git(&repo, &["checkout", "-q", "-b", "side"]);
    write(&repo.join("side.txt"), "side\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Side work"]);
    git(&repo, &["checkout", "-q", "dev"]);
    write(&repo.join("dev.txt"), "dev\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Dev work"]);
    git(
        &repo,
        &[
            "merge",
            "-q",
            "--no-ff",
            "side",
            "-m",
            "Merge side into dev",
        ],
    );
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let run = bump(&app, &[], "");
    assert!(run.report.contains("Commits: 4."), "{}", run.report);
    assert!(run.full.contains("### Commits (4)"), "{}", run.full);
    assert!(run.full.contains(" Merge side into dev\n"), "{}", run.full);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_report_is_written_from_a_partial_clone_whose_remote_is_gone() {
    let dir = scratch("partial");
    let (repo, old, _) = rune(&dir);
    let url = format!("file://{}", repo.display());
    let app = app(&dir, &url, &old, "fn main() {}\n");
    // A clone made with the blob filter, as an earlier script made it, whose promisor remote can
    // no longer serve a missing blob (the lazy fetch that failed on a Mac).
    git(&repo, &["config", "uploadpack.allowFilter", "true"]);
    let clone = app.join("target/rune-src");
    std::fs::create_dir_all(app.join("target")).unwrap();
    git(
        &app,
        &[
            "clone",
            "-q",
            "--bare",
            "--filter=blob:none",
            &url,
            "target/rune-src",
        ],
    );
    assert_eq!(git(&clone, &["config", "remote.origin.promisor"]), "true");
    git(
        &clone,
        &["remote", "set-url", "origin", "file:///nonexistent/rune"],
    );
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}\n{}", run.stderr, run.report);
    assert!(run.report.contains("- Wider fields\n"), "{}", run.report);
    assert!(
        run.full.contains("Lists scroll with momentum."),
        "{}",
        run.full
    );
    // The clone left behind holds every blob.
    let partial = Command::new("git")
        .arg("-C")
        .arg(&clone)
        .args([
            "config",
            "--get-regexp",
            r"^(remote\..*\.promisor|extensions\.partialclone)$",
        ])
        .output()
        .unwrap();
    assert!(!partial.status.success(), "the clone is still partial");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_bump_with_two_thousand_notes_fits_a_pull_request_body() {
    let dir = scratch("big");
    let (repo, old, _) = rune(&dir);
    for i in 0..2000 {
        write(
            &repo.join(format!("changelog/unreleased/2026-12-11-note-{i:04}.md")),
            &format!(
                "Some front matter\n\n## Lists scroll with momentum in view number {i:04}\n\n{}\n",
                "A long description of the change. ".repeat(20)
            ),
        );
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Many notes"]);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}", run.stderr);
    let r = &run.report;
    assert!(
        r.chars().count() <= 60_000,
        "{} characters",
        r.chars().count()
    );
    // The checks come first, the titles last, newest first, and the rest are counted.
    assert!(r.find("## Checks").unwrap() < r.find("Commits: 2.").unwrap());
    assert!(r.contains("- Lists scroll with momentum in view number 1999\n"));
    assert!(!r.contains("- Lists scroll with momentum in view number 0000\n"));
    assert!(!r.contains("A long description"));
    let last = r.trim_end().lines().last().unwrap();
    assert!(
        last.starts_with("and ") && last.contains(" more: "),
        "{last}"
    );
    let shown = r.matches("- Lists scroll with momentum").count();
    let more: usize = last
        .trim_start_matches("and ")
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // The 2,000 notes and the two of the first commit, the newest first.
    assert_eq!(shown + more, 2002, "{last}");
    // The full report keeps every note in full.
    assert_eq!(run.full.matches("A long description").count(), 2000 * 20);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn notes_are_titled_by_setext_headings_and_ordered_by_commit_even_with_spaces_in_names() {
    let dir = scratch("order");
    let (repo, old, _) = rune(&dir);
    write(
        &repo.join("changelog/unreleased/zzz first note.md"),
        "Setext title\n============\n\nText.\n",
    );
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "First note"]);
    write(
        &repo.join("changelog/unreleased/aaa-second.md"),
        "# Second added\n",
    );
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Second note"]);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}", run.stderr);
    let r = &run.report;
    let second = r.find("- Second added\n").expect(r);
    let first = r.find("- Setext title\n").expect(r);
    assert!(second < first, "newest commit first:\n{r}");
    assert!(!r.contains("zzz"), "{r}");
    assert!(run.full.contains("Text."), "{}", run.full);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_huge_changelog_addition_keeps_the_commit_count_and_the_closing_line() {
    let dir = scratch("hugeadd");
    let (repo, old, _) = rune(&dir);
    let mut changelog = std::fs::read_to_string(repo.join("CHANGELOG.md")).unwrap();
    for i in 0..4000 {
        changelog.push_str(&format!(
            "- Entry number {i} with some words to fill space.\n"
        ));
    }
    write(&repo.join("CHANGELOG.md"), &changelog);
    for i in 0..2000 {
        write(
            &repo.join(format!("changelog/unreleased/2026-12-11-note-{i:04}.md")),
            &format!("# Note title number {i:04} padded to be long enough\n"),
        );
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "Many"]);
    let app = app(
        &dir,
        &format!("file://{}", repo.display()),
        &old,
        "fn main() {}\n",
    );
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}", run.stderr);
    let r = &run.report;
    assert!(r.chars().count() <= 60_000, "{}", r.chars().count());
    assert!(r.contains("Commits: 2."), "the count is kept");
    assert!(
        !r.contains("Entry number 3999"),
        "the big addition is left out"
    );
    let last = r.trim_end().lines().last().unwrap();
    assert!(
        last.starts_with("and ") && last.contains(" more: "),
        "{last}"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_rune_that_lists_no_patches_takes_the_table_away() {
    let dir = scratch("nopatch");
    let (repo, old, _) = rune(&dir);
    write(
        &repo.join("Cargo.toml"),
        "[workspace]\nmembers = []\n\n[profile.dev]\ndebug = false\n",
    );
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "No patches"]);
    let url = format!("file://{}", repo.display());
    let app = app(&dir, &url, &old, "fn main() {}\n");
    let run = bump(&app, &[], "");
    assert_eq!(run.code, complete_here(), "{}\n{}", run.stderr, run.report);

    // The table and the comment above it go; what follows it stays, one blank line before it.
    let manifest = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("[patch.crates-io]"), "{manifest}");
    assert!(!manifest.contains("# Cargo does not inherit"), "{manifest}");
    assert!(!manifest.contains("winit ="), "{manifest}");
    assert!(
        manifest.contains("\n\n# As Rune's own workspace"),
        "{manifest}"
    );
    assert!(!manifest.contains("\n\n\n"), "{manifest}");
    assert!(manifest.contains("[profile.dev]\n"));
    assert!(
        run.report.contains("`[patch.crates-io]`: removed winit, ")
            && run
                .report
                .contains("naga, as Rune's Cargo.toml lists them."),
        "{}",
        run.report
    );
    std::fs::remove_dir_all(dir).ok();
}
