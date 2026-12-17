//! The `generated` key of a repo: globs of generated files and the command
//! that writes them (repos.md section 2).

use super::*;

const SCREENS: &str = "# generated = [{ paths = \"app/screens/*.txt\", regenerate = \"cd app && UPDATE_SCREENS=1 cargo test -q\" }]";

fn with_generated(line: &str) -> String {
    let text = testing::text("yard.db");
    assert!(text.contains(SCREENS), "the example names the key");
    text.replacen(SCREENS, line, 1)
}

#[test]
fn generated_entries_load_in_order_and_default_to_none() {
    let config = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].generated.is_empty());

    let text = with_generated(
        "generated = [\n\
         { paths = \"app/screens/*.txt\", regenerate = \"cd app && UPDATE_SCREENS=1 cargo test -q\" },\n\
         { paths = \"**/*.snap\", regenerate = \"cargo insta accept\" },\n\
         ]",
    );
    let config = Config::parse(&text, Path::new("")).unwrap();
    let generated = &config.repos["example/widgets"].generated;
    assert_eq!(generated.len(), 2);
    assert_eq!(generated[0].paths.as_str(), "app/screens/*.txt");
    assert_eq!(
        generated[0].regenerate,
        "cd app && UPDATE_SCREENS=1 cargo test -q"
    );
    let first = Generated::matching(generated, "app/screens/home.txt").unwrap();
    assert_eq!(first.regenerate, generated[0].regenerate);
    let second = Generated::matching(generated, "src/ui/a.snap").unwrap();
    assert_eq!(second.regenerate, "cargo insta accept");
    assert!(Generated::matching(generated, "app/src/ui_tests.rs").is_none());
}

#[test]
fn an_empty_command_a_bad_glob_or_an_unknown_key_fails_the_load() {
    for (line, says) in [
        (
            "generated = [{ paths = \"app/screens/*.txt\", regenerate = \" \" }]",
            "empty regenerate command",
        ),
        (
            "generated = [{ paths = \"app/[ab\", regenerate = \"make\" }]",
            "glob",
        ),
        (
            "generated = [{ paths = \"a/*.txt\", regenerate = \"make\", run = \"x\" }]",
            "unknown field",
        ),
        ("generated = [{ paths = \"a/*.txt\" }]", "regenerate"),
    ] {
        let error = Config::parse(&with_generated(line), Path::new("")).unwrap_err();
        assert!(error.to_string().contains(says), "{line}: {error}");
    }
}

#[test]
fn a_glob_matching_no_tracked_file_is_a_warning_not_a_refusal() {
    let text = with_generated(
        "generated = [\n\
         { paths = \"app/screens/*.txt\", regenerate = \"make screens\" },\n\
         { paths = \"docs/*.svg\", regenerate = \"make drawings\" },\n\
         ]",
    );
    let mut config = Config::parse(&text, Path::new("")).unwrap();
    // No clone on this host: nothing is checked.
    let clones = crate::testing::TempDir::new("config-generated", "clones");
    config.clones = clones.to_path_buf();
    assert!(config.generated_warnings().is_empty());

    let clone = clones.join("example/widgets");
    std::fs::create_dir_all(clone.join("app/screens")).unwrap();
    std::fs::write(clone.join("app/screens/home.txt"), "drawing\n").unwrap();
    // An untracked file is not counted.
    std::fs::create_dir_all(clone.join("docs")).unwrap();
    std::fs::write(clone.join("docs/a.svg"), "<svg/>\n").unwrap();
    let git = |args: &[&str]| {
        let status = crate::testing::command("git")
            .arg("-C")
            .arg(&clone)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["add", "app/screens/home.txt"]);
    git(&["commit", "--quiet", "-m", "screens"]);
    // A clone with no fetched origin/main cannot be listed: nothing is checked.
    assert!(config.generated_warnings().is_empty());
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);

    let warnings = config.generated_warnings();
    assert_eq!(
        warnings,
        [
            "[repos.\"example/widgets\"] generated \"docs/*.svg\" matches no file tracked in the repo"
        ]
    );
}

#[test]
fn a_stale_checkout_with_a_matching_file_on_origin_main_gives_no_warning() {
    let text = with_generated(
        "generated = [{ paths = \"app/screens/*.txt\", regenerate = \"make screens\" }]",
    );
    let mut config = Config::parse(&text, Path::new("")).unwrap();
    let clones = crate::testing::TempDir::new("config-generated", "stale");
    config.clones = clones.to_path_buf();
    let clone = clones.join("example/widgets");
    std::fs::create_dir_all(&clone).unwrap();
    let git = |args: &[&str]| {
        let status = crate::testing::command("git")
            .arg("-C")
            .arg(&clone)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "old"]);
    std::fs::create_dir_all(clone.join("app/screens")).unwrap();
    std::fs::write(clone.join("app/screens/home.txt"), "drawing\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "new"]);
    // origin/main is the new commit; the checkout stays on the old one.
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    assert!(config.generated_warnings().is_empty());
}

#[test]
fn the_globs_match_the_tree_of_the_configured_base_branch_not_origin_main() {
    let text = with_generated(
        "generated = [{ paths = \"app/screens/*.txt\", regenerate = \"make screens\" }]",
    );
    let mut config = Config::parse(&text, Path::new("")).unwrap();
    let clones = crate::testing::TempDir::new("config-generated", "branch");
    config.clones = clones.to_path_buf();
    let clone = clones.join("example/widgets");
    std::fs::create_dir_all(&clone).unwrap();
    let git = |args: &[&str]| {
        let status = crate::testing::command("git")
            .arg("-C")
            .arg(&clone)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "bare"]);
    git(&["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    std::fs::create_dir_all(clone.join("app/screens")).unwrap();
    std::fs::write(clone.join("app/screens/home.txt"), "drawing\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "screens"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);

    config.repos.get_mut("example/widgets").unwrap().base_branch = "trunk".into();
    // origin/main has the file, origin/trunk does not: the base branch decides.
    assert_eq!(config.generated_warnings().len(), 1);
    config.repos.get_mut("example/widgets").unwrap().base_branch = "main".into();
    assert!(config.generated_warnings().is_empty());
}
