//! `scripts/quarantine-check.sh` (t-897): a branch fails when its
//! quarantine.txt has a line main's history removed.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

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

fn write(root: &Path, text: &str) {
    let full = root.join("yard/scripts/quarantine.txt");
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, text).unwrap();
}

#[test]
fn a_branch_that_brings_back_a_line_main_removed_fails() {
    let root = hermetic::temp_path("quarantine-check-bring-back");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    git(&root, &["checkout", "-qb", "branch"]);
    write(&root, "a::b t-1\nc::d t-2\ne::f t-3\n");
    git(&root, &["commit", "-qam", "branch adds"]);
    git(&root, &["checkout", "-q", "main"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    let removed_by = head(&root);
    git(&root, &["checkout", "-q", "branch"]);
    git(
        &root,
        &[
            "merge",
            "-q",
            "-s",
            "ours",
            "main",
            "-m",
            "merge main, keep ours",
        ],
    );

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_BASE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "should fail: {text}");
    assert!(text.contains("a::b t-1"), "names the line: {text}");
    assert!(
        text.contains(&removed_by),
        "names the removing commit {removed_by}: {text}"
    );
}

#[test]
fn a_branch_adding_a_brand_new_line_passes() {
    let root = hermetic::temp_path("quarantine-check-new-line");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    git(&root, &["checkout", "-qb", "branch"]);
    write(&root, "c::d t-2\ne::f t-3\n");
    git(&root, &["commit", "-qam", "branch adds e::f"]);

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_BASE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "should pass: {text}");
}

#[test]
fn on_main_a_brought_back_line_only_warns() {
    let root = hermetic::temp_path("quarantine-check-main-warns");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    let removed_by = head(&root);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["commit", "-qam", "a squash brings a::b back"]);

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_MODE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "should only warn: {text}");
    assert!(
        text.contains("warning") && text.contains("a::b t-1") && text.contains(&removed_by),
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
    if matches!(base.last().map(String::as_str), Some("mod" | "lib" | "main")) {
        base.pop();
    }
    // `x_tests.rs` is either module `x_tests` or, by `#[path]`, `x::tests`.
    let mut alt = base.clone();
    if let Some(last) = alt.last_mut() {
        if let Some(stem) = last.strip_suffix("_tests") {
            *last = stem.to_string();
            alt.push("tests".to_string());
        }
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
    let list = std::fs::read_to_string(Path::new(CRATE).join("scripts/quarantine.txt")).unwrap();
    let missing: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|name| !sources.iter().any(|(p, s)| declares_test(p, s, name)))
        .collect();
    assert!(
        missing.is_empty(),
        "quarantine.txt names tests no file declares: {missing:?}"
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
    assert!(!declares_test(path, text, "ui::owner_cards::owner_cards::tests::here"));
    assert!(!declares_test(path, text, "ui::owner_cards::here"));
    assert!(!declares_test(path, text, "owner_cards::tests::here"));
}
