//! A check that a lookup is never asserted to succeed (t-1255): outside tests, no file under
//! `src/ui` follows a `find(..)` or `find_map(..)` with `.expect(` or `.unwrap()` in the same
//! chain. A screen's hooks find their screen in the whole state, and Rune may call a hook after
//! its screen has left the stack (a pop slides it off while it is still drawn), so the lookup can
//! fail. A case that is safe says why on the line before it, or on its own line, with
//! `// find-ok: <reason>`.

use std::path::{Path, PathBuf};

const MARK: &str = "// find-ok:";

#[test]
fn no_lookup_under_src_ui_is_asserted_to_succeed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("ui.rs")];
    walk(&root.join("ui"), &mut files);
    let mut found = Vec::new();
    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a source file reads");
        let shown = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        found.extend(
            asserted(&source)
                .into_iter()
                .map(|line| format!("src/{shown}:{line}")),
        );
    }
    assert!(
        found.is_empty(),
        "a find(..) followed by .expect( or .unwrap() can panic when its screen has gone; \
         return an Option instead, or say why it is safe with `{MARK} <reason>`:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_finds_an_asserted_lookup_and_passes_a_total_one() {
    let bad = "fn edit(st: &mut State) -> &mut TextEdit {\n    \
               &mut find(st)\n        .expect(\"open\")\n        .edit\n}\n";
    assert_eq!(asserted(bad), vec![2]);
    assert_eq!(
        asserted("let t = s.iter().find(|x| x.0 == 1).unwrap();"),
        vec![1]
    );
    assert_eq!(
        asserted("let s = find(st).and_then(|s| s.pause.as_mut()).expect(\"x\");"),
        vec![1]
    );
    let fine = "fn edit(st: &mut State) -> Option<&mut TextEdit> {\n    \
                find(st).map(|s| &mut s.edit)\n}\n\
                let n = find(st).map(|s| s.n).unwrap_or(0);\n\
                if let Some(c) = find(st) { c.x.unwrap(); }\n\
                let v = refind(st).unwrap();\n";
    assert_eq!(asserted(fine), Vec::<usize>::new());
    let reasoned = "// find-ok: the id came off the stack this frame\nlet s = find(st).unwrap();\n\
                    let t = find(st).unwrap(); // find-ok: checked just above\n";
    assert_eq!(asserted(reasoned), Vec::<usize>::new());
    let tests = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { find(st).unwrap(); }\n}\n";
    assert_eq!(asserted(tests), Vec::<usize>::new());
    // A brace in a string or a char literal does not end the test module early.
    let braces = "#[cfg(test)]\nmod tests {\n    fn b() { panic!(\"no {k\"); let c = '}'; }\n    \
                  fn c() { find(st).unwrap(); }\n}\nfn d() { find(st).unwrap(); }\n";
    assert_eq!(asserted(braces), vec![6]);
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("src/ui reads")
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The 1-based lines of `source`, outside `#[cfg(test)]` items, where a `find(` or `find_map(`
/// chain reaches `.expect(` or `.unwrap()` with no `find-ok` reason.
fn asserted(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let kept = without_tests(&lines);
    // The kept text, joined, with each byte's line.
    let mut text = String::new();
    let mut line_of = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !kept[i] {
            continue;
        }
        let code = line.split("//").next().unwrap_or_default();
        text.push_str(code);
        text.push('\n');
        line_of.extend(std::iter::repeat_n(i, code.len() + 1));
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for needle in ["find(", "find_map("] {
        let mut from = 0;
        while let Some(at) = text[from..].find(needle).map(|i| from + i) {
            from = at + needle.len();
            let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
            if at > 0 && ident(bytes[at - 1]) {
                continue;
            }
            if !chain_asserts(&text[at + needle.len() - 1..]) {
                continue;
            }
            let line = line_of[at];
            let reasoned =
                lines[line].contains(MARK) || (line > 0 && lines[line - 1].contains(MARK));
            if !reasoned && !out.contains(&(line + 1)) {
                out.push(line + 1);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Whether the chain that starts at a lookup's `(` reaches `.expect(` or `.unwrap()` before
/// the statement or expression it is in ends.
fn chain_asserts(rest: &str) -> bool {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut prev = ' ';
    for (i, c) in rest.char_indices() {
        if in_str {
            if c == '"' && prev != '\\' {
                in_str = false;
            }
            prev = if prev == '\\' && c == '\\' { ' ' } else { c };
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' | '{' if depth > 0 || c == '(' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            // At depth 0 a block, a statement's end or an argument's end ends the chain.
            '{' | ';' | ',' if depth == 0 => return false,
            '.' if depth == 0 => {
                let tail = rest[i..].trim_start_matches(|ch: char| ch == '.' || ch.is_whitespace());
                if tail.starts_with("expect(") || tail.starts_with("unwrap()") {
                    return true;
                }
            }
            _ => {}
        }
        prev = c;
    }
    false
}

/// Which lines are kept: every line but those of an item marked `#[cfg(test)]`.
fn without_tests(lines: &[&str]) -> Vec<bool> {
    let mut kept = vec![true; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() != "#[cfg(test)]" {
            i += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut opened = false;
        let mut in_str = false;
        while i < lines.len() {
            kept[i] = false;
            let code = lines[i].split("//").next().unwrap_or_default();
            let mut chars = code.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\\' if in_str => {
                        chars.next();
                    }
                    '"' => in_str = !in_str,
                    // A char literal, '{' or '}'.
                    '\'' if !in_str && matches!(chars.peek(), Some('{' | '}')) => {
                        chars.next();
                    }
                    '{' if !in_str => {
                        depth += 1;
                        opened = true;
                    }
                    '}' if !in_str => depth -= 1,
                    _ => {}
                }
            }
            let ends = if opened {
                depth <= 0
            } else {
                code.trim_end().ends_with(';')
            };
            i += 1;
            if ends {
                break;
            }
        }
    }
    kept
}
