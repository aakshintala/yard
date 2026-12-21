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
        if is_test_file(&path, &root) {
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

fn is_test_file(path: &Path, root: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name.ends_with("_tests.rs")
        || name == "tests.rs"
        || path
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .is_some_and(|parent| parent.components().any(|part| part.as_os_str() == "tests"))
}

#[test]
fn test_files_beneath_tests_directories_are_not_linted() {
    let root = Path::new("/checkout/tests/src");
    assert!(is_test_file(&root.join("ui/thread/tests/files.rs"), root));
    assert!(is_test_file(
        &root.join("ui/thread/tests/nested/read.rs"),
        root
    ));
    assert!(!is_test_file(
        &root.join("ui/thread/testsuite/files.rs"),
        root
    ));
    assert!(!is_test_file(&root.join("ui/thread.rs"), root));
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
    // A `//` in a string is not a comment: the lookup after it is still seen.
    let url = "let u = items.iter().find(|x| x.url == \"https://example.com\").unwrap();";
    assert_eq!(asserted(url), vec![1]);
    // Nor does one hide the end of a test module that holds a URL.
    let in_tests = "#[cfg(test)]\nmod tests {\n    const U: &str = \"https://x\"; // }\n}\n\
                    fn d() { find(st).unwrap(); }\n";
    assert_eq!(asserted(in_tests), vec![5]);
    // A comment between the name and its `(`, or inside the chain, does not hide the assert.
    let spaced = "let a = find /* c */ (st).expect(\"screen open\");\n\
                  let b = find(st) /* c */ .unwrap /* c */ ();\n\
                  let c = find\n    (st)\n    .unwrap();\n";
    assert_eq!(asserted(spaced), vec![1, 2, 3]);
    // Text in a comment is not code, a raw string is whole, and a nested block comment ends.
    let quiet = "// find(st).unwrap()\n/* a /* find(st).unwrap() */ find(st).unwrap() */\n\
                 let r = r#\"a \" // b\"#; let t = find(st).map(|s| s.n);\n";
    assert_eq!(asserted(quiet), Vec::<usize>::new());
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

/// `source` with every comment turned into spaces (newlines stay, so lines keep their numbers)
/// and every string, raw string and char literal left whole, so a `//` inside a string is not
/// taken for a comment.
fn strip_comments(source: &str) -> String {
    let c: Vec<char> = source.chars().collect();
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < c.len() {
        let next = c.get(i + 1).copied();
        match c[i] {
            '/' if next == Some('/') => {
                while i < c.len() && c[i] != '\n' {
                    out.push(' ');
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                let mut depth = 0;
                while i < c.len() {
                    let pair = (c[i], c.get(i + 1).copied());
                    if pair == ('/', Some('*')) {
                        depth += 1;
                        out.push_str("  ");
                        i += 2;
                    } else if pair == ('*', Some('/')) {
                        depth -= 1;
                        out.push_str("  ");
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        out.push(if c[i] == '\n' { '\n' } else { ' ' });
                        i += 1;
                    }
                }
            }
            '"' => i = copy_string(&c, i, &mut out),
            'r' if raw_string_at(&c, i).is_some()
                && (i == 0
                    || !ident(c[i - 1])
                    || (c[i - 1] == 'b' && (i == 1 || !ident(c[i - 2])))) =>
            {
                let (hashes, quote) = raw_string_at(&c, i).unwrap_or_default();
                out.extend(&c[i..=quote]);
                i = quote + 1;
                while i < c.len() {
                    let closes = c[i] == '"' && (1..=hashes).all(|k| c.get(i + k) == Some(&'#'));
                    out.push(c[i]);
                    i += 1;
                    if closes {
                        out.extend(std::iter::repeat_n('#', hashes));
                        i += hashes;
                        break;
                    }
                }
            }
            '\'' if next == Some('\\') => {
                // An escaped char literal: copy to its closing quote.
                out.extend(&c[i..(i + 3).min(c.len())]);
                i += 3;
                while i < c.len() && c[i] != '\'' {
                    out.push(c[i]);
                    i += 1;
                }
                if i < c.len() {
                    out.push('\'');
                    i += 1;
                }
            }
            '\'' if c.get(i + 2) == Some(&'\'') => {
                out.extend(&c[i..i + 3]);
                i += 3;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// For an `r` that may open a raw string: its `#` count and the index of its opening quote.
fn raw_string_at(c: &[char], r: usize) -> Option<(usize, usize)> {
    let hashes = c[r + 1..].iter().take_while(|&&ch| ch == '#').count();
    (c.get(r + 1 + hashes) == Some(&'"')).then_some((hashes, r + 1 + hashes))
}

/// Copies the string literal that opens at `c[start]` into `out`; returns the index after it.
fn copy_string(c: &[char], start: usize, out: &mut String) -> usize {
    out.push('"');
    let mut i = start + 1;
    while i < c.len() {
        let ch = c[i];
        out.push(ch);
        i += 1;
        if ch == '\\' && i < c.len() {
            out.push(c[i]);
            i += 1;
        } else if ch == '"' {
            break;
        }
    }
    i
}

/// The 1-based lines of `source`, outside `#[cfg(test)]` items, where a `find(` or `find_map(`
/// chain reaches `.expect(` or `.unwrap()` with no `find-ok` reason.
fn asserted(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let stripped = strip_comments(source);
    let code_lines: Vec<&str> = stripped.lines().collect();
    let kept = without_tests(&code_lines);
    // The kept code, joined, with each byte's line.
    let mut text = String::new();
    let mut line_of = Vec::new();
    for (i, code) in code_lines.iter().enumerate() {
        if !kept[i] {
            continue;
        }
        text.push_str(code);
        text.push('\n');
        line_of.extend(std::iter::repeat_n(i, code.len() + 1));
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for name in ["find", "find_map"] {
        for (at, _) in text.match_indices(name) {
            if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
                continue;
            }
            // Space between the name and its `(` is allowed: rustfmt keeps a comment there.
            let after = &text[at + name.len()..];
            let call = after.trim_start();
            if !call.starts_with('(') {
                continue;
            }
            let paren = at + name.len() + (after.len() - call.len());
            if !chain_asserts(&text[paren..]) {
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

/// Whether `tail` starts with a call of `name`, spaces allowed; `empty` wants no arguments.
fn calls(tail: &str, name: &str, empty: bool) -> bool {
    let Some(t) = tail.trim_start().strip_prefix(name) else {
        return false;
    };
    let Some(t) = t.trim_start().strip_prefix('(') else {
        return false;
    };
    !empty || t.trim_start().starts_with(')')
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
                let tail = &rest[i + 1..];
                if calls(tail, "expect", false) || calls(tail, "unwrap", true) {
                    return true;
                }
            }
            _ => {}
        }
        prev = c;
    }
    false
}

/// Which lines are kept: every line but those of an item marked `#[cfg(test)]`. `lines` have
/// their comments blanked.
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
            let code = lines[i];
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
