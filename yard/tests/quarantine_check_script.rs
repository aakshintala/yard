//! `scripts/quarantine-check.sh` (t-897, t-969): a branch fails when it has
//! a quarantine entry file whose path main's history deleted.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const DIR: &str = "yard/scripts/quarantine";

fn git(root: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn head(root: &Path) -> String {
    let output = hermetic::command("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim()[..12].to_string()
}

fn add(root: &Path, name: &str, ticket: &str) {
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), format!("{ticket}\n")).unwrap();
}

fn remove(root: &Path, name: &str) {
    std::fs::remove_file(root.join(DIR).join(name)).unwrap();
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

/// A repo whose main has entries `a::b` and `c::d`.
fn repo(name: &str) -> PathBuf {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    add(&root, "a::b", "t-1");
    add(&root, "c::d", "t-2");
    std::fs::write(root.join(DIR).join("README"), "the rule\n").unwrap();
    commit(&root, "base");
    root
}

fn check(root: &Path, env: (&str, &str)) -> (bool, String) {
    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(root)
        .env(env.0, env.1)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

#[test]
fn a_branch_that_recreates_an_entry_main_deleted_fails() {
    let root = repo("quarantine-check-bring-back");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    let removed_by = head(&root);
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    add(&root, "a::b", "t-1");
    commit(&root, "branch recreates a::b");

    let (ok, text) = check(&root, ("FILE_SIZE_BASE", "main"));
    assert!(!ok, "should fail: {text}");
    assert!(
        text.contains(&format!("{DIR}/a::b")),
        "names the entry: {text}"
    );
    assert!(
        text.contains(&removed_by),
        "names the deleting commit {removed_by}: {text}"
    );
}

#[test]
fn a_branch_adding_a_brand_new_entry_passes() {
    let root = repo("quarantine-check-new-entry");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "e::f", "t-3");
    commit(&root, "branch adds e::f");

    let (ok, text) = check(&root, ("FILE_SIZE_BASE", "main"));
    assert!(ok, "should pass: {text}");
}

#[test]
fn a_branch_cut_before_a_removal_that_merges_it_passes() {
    let root = repo("quarantine-check-merges-removal");
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "e::f", "t-3");
    commit(&root, "branch adds e::f");
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    assert!(!root.join(DIR).join("a::b").exists());

    let (ok, text) = check(&root, ("FILE_SIZE_BASE", "main"));
    assert!(ok, "should pass: {text}");
}

#[test]
fn on_main_a_brought_back_entry_only_warns() {
    let root = repo("quarantine-check-main-warns");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    let removed_by = head(&root);
    add(&root, "a::b", "t-1");
    commit(&root, "a squash brings a::b back");

    let (ok, text) = check(&root, ("FILE_SIZE_MODE", "main"));
    assert!(ok, "should only warn: {text}");
    assert!(
        text.contains("warning") && text.contains("a::b") && text.contains(&removed_by),
        "{text}"
    );
}

/// Every .rs file under `dir`, skipping build output.
fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && !name.to_string_lossy().starts_with('.') {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// True when `path`/`text` declares the test `name` (a full libtest name):
/// `#[test] fn <leaf>(` outside a comment, in a file whose path or `mod`
/// sits at exactly the name's module path.
fn declares_test(path: &Path, text: &str, name: &str) -> bool {
    let (module, leaf) = name.rsplit_once("::").unwrap_or(("", name));
    let decl = format!("fn {leaf}(");
    let lines: Vec<&str> = text.lines().collect();
    let is_test = lines.iter().enumerate().any(|(i, l)| {
        let t = l.trim_start();
        !t.starts_with("//")
            && t.contains(&decl)
            && lines[i.saturating_sub(4)..i]
                .iter()
                .any(|p| p.trim() == "#[test]")
    });
    // The module path the file itself sits at: its components under `src`,
    // `mod.rs` naming its directory, and `x_tests.rs` (a `#[path]` child) as
    // `x::tests`. Inline `mod` blocks then follow, in declaration order.
    let comps: Vec<String> = path
        .with_extension("")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let mut base: Vec<String> = match comps.iter().position(|c| c == "src") {
        Some(i) => comps[i + 1..].to_vec(),
        None => Vec::new(),
    };
    if matches!(
        base.last().map(String::as_str),
        Some("mod" | "lib" | "main")
    ) {
        base.pop();
    }
    // `x_tests.rs` is either module `x_tests` or, by `#[path]`, `x::tests`.
    let mut alt = base.clone();
    if let Some(last) = alt.last_mut()
        && let Some(stem) = last.strip_suffix("_tests")
    {
        *last = stem.to_string();
        alt.push("tests".to_string());
    }
    let segs: Vec<&str> = module.split("::").filter(|s| !s.is_empty()).collect();
    [base, alt].iter().any(|base| {
        if segs.len() < base.len() || segs[..base.len()].iter().zip(base).any(|(a, b)| a != b) {
            return false;
        }
        let mut from = 0;
        segs[base.len()..].iter().all(|seg| {
            let needle = format!("mod {seg}");
            match text[from..].find(&needle) {
                Some(at) => {
                    from += at + needle.len();
                    true
                }
                None => false,
            }
        })
    }) && is_test
}

/// t-981: the skip matches a test by its exact name, so a line naming a
/// renamed or moved test skips nothing while it reads as quarantined.
#[test]
fn every_quarantined_line_names_a_test_in_the_repo() {
    let repo = Path::new(CRATE).parent().unwrap();
    let mut files = Vec::new();
    rust_files(&repo.join("yard"), &mut files);
    rust_files(&repo.join("app"), &mut files);
    let sources: Vec<(std::path::PathBuf, String)> = files
        .into_iter()
        .filter_map(|f| std::fs::read_to_string(&f).ok().map(|s| (f, s)))
        .collect();
    let names: Vec<String> = std::fs::read_dir(Path::new(CRATE).join("scripts/quarantine"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != "README")
        .collect();
    let missing: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !sources.iter().any(|(p, s)| declares_test(p, s, name)))
        .collect();
    assert!(
        missing.is_empty(),
        "scripts/quarantine names tests no file declares: {missing:?}"
    );
}

#[test]
fn a_quarantine_name_with_the_wrong_module_or_a_non_test_fn_is_refused() {
    let path = Path::new("app/src/ui/owner_cards_tests.rs");
    let text = "// fn gone(\nfn helper() {}\n#[test]\nfn here() {}\n";
    let ok = "ui::owner_cards::tests::here";
    assert!(declares_test(path, text, ok));
    assert!(!declares_test(path, text, "ui::elsewhere::tests::here"));
    assert!(!declares_test(path, text, "ui::owner_cards::tests::helper"));
    assert!(!declares_test(path, text, "ui::owner_cards::tests::gone"));
    // Reordered, repeated or extra segments are not the registered name.
    assert!(!declares_test(path, text, "owner_cards::ui::tests::here"));
    assert!(!declares_test(
        path,
        text,
        "ui::owner_cards::owner_cards::tests::here"
    ));
    assert!(!declares_test(path, text, "ui::owner_cards::here"));
    assert!(!declares_test(path, text, "owner_cards::tests::here"));
}
