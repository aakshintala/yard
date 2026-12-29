//! A check that no module under `src` is declared by a macro (t-2503). `cargo fmt` does not
//! follow a module that a `macro_rules!` body declares, so a screen or read declared that way
//! escapes the format check. A module is declared by a plain `pub mod <name>;` item outside any
//! macro. This file is skipped: it names the pattern it looks for.

use std::path::{Path, PathBuf};

/// The start of a module declared from a macro's repeated body: `pub mod $module;` and the like.
const NEEDLE: &str = "mod $";

#[test]
fn no_module_under_src_is_declared_by_a_macro() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut found = Vec::new();
    for path in files {
        if path.ends_with("macro_mods_tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a source file reads");
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (index, line) in source.lines().enumerate() {
            if line.contains(NEEDLE) {
                found.push(format!("src/{shown}:{}", index + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "cargo fmt does not follow a module a macro declares; write `pub mod <name>;` as a plain \
         item outside the macro:\n{}",
        found.join("\n")
    );
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory reads") {
        let path = entry.expect("a directory entry reads").path();
        if path.is_dir() {
            walk(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}
