//! A check that no module under `src` is declared by a macro (t-2503). `cargo fmt` does not
//! follow a module that a `macro_rules!` body declares, so a screen or read declared that way
//! escapes the format check. A module is declared by a plain `pub mod <name>;` item outside any
//! macro. This file is skipped: it names the words it looks for.

use std::path::{Path, PathBuf};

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
        found.extend(
            macro_mod_lines(&source)
                .into_iter()
                .map(|line| format!("src/{shown}:{line}")),
        );
    }
    assert!(
        found.is_empty(),
        "cargo fmt does not follow a module a macro declares; write `pub mod <name>;` as a plain \
         item outside the macro:\n{}",
        found.join("\n")
    );
}

#[test]
fn a_module_declared_in_a_macro_body_is_found_under_a_literal_name() {
    let source = "macro_rules! screens {\n    () => {\n        pub mod child;\n    };\n}\n";
    assert_eq!(macro_mod_lines(source), vec![3]);
}

/// The 1-based lines of `source` that declare a module inside a `macro_rules!` body, whether the
/// name is a metavariable or a literal. A body runs from its `macro_rules!` line to the brace that
/// closes it; a line in it that has the word `mod` is a declaration.
fn macro_mod_lines(source: &str) -> Vec<usize> {
    let mut found = Vec::new();
    // Brace depth inside the current body, and whether its first brace has been seen.
    let mut body: Option<(i64, bool)> = None;
    for (index, line) in source.lines().enumerate() {
        if body.is_none() && line.contains("macro_rules!") {
            body = Some((0, false));
        }
        let Some((depth, opened)) = body.as_mut() else {
            continue;
        };
        if line
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| word == "mod")
        {
            found.push(index + 1);
        }
        for c in line.chars() {
            match c {
                '{' => {
                    *depth += 1;
                    *opened = true;
                }
                '}' => *depth -= 1,
                _ => {}
            }
        }
        if *opened && *depth <= 0 {
            body = None;
        }
    }
    found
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
