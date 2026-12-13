//! The hermetic-test lint: no test code in the workspace starts a child,
//! makes a temp dir or reads the host's environment except through the
//! helpers in yard's `src/testing/hermetic.rs`. A test that does would pass
//! on one host and fail on a host whose environment differs.

use crate::regex;
use std::path::{Path, PathBuf};

/// Every place test code in the workspace at `manifest` (the dir holding its
/// `Cargo.toml`) goes around the helpers, as `<file>:<line>: <advice>`, the
/// file relative to `manifest`, sorted. Every package of the workspace is
/// checked, not one alone.
pub fn check(manifest: &Path) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for root in roots(manifest)? {
        rust_files(&root, &mut files);
    }
    let test_files = test_files(&files);
    let mut found = Vec::new();
    for file in &files {
        if file.ends_with("src/testing/hermetic.rs") {
            continue;
        }
        let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let name = file.strip_prefix(manifest).unwrap_or(file).display();
        for (line, what) in scan(&text, test_files.contains(file)) {
            found.push(format!("{name}:{}: {what}", line + 1));
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// What test code may not do, and what to do instead: a regex over the
/// code (comments and string literals blanked) and the advice. Each
/// spelling that reaches the same function is one rule's: a path with
/// spaces in it, an import by name, in braces or by glob, and a rename
/// with `as`. A line, or the line above it, that says `hermetic:` and why
/// is let through: a variable the test itself set for a child, or an
/// opt-in switch for a test that needs the host.
const RULES: &[(&str, &str)] = &[
    (
        r"\bCommand\s*::\s*new\b|\bCommand\s+as\s",
        "start a child with testing::command, which clears its environment",
    ),
    (
        r"\btemp_dir\s*\(\s*\)",
        "make scratch paths with testing::TempDir or testing::temp_path",
    ),
    (
        r"\benv\s*::\s*(var|var_os|vars|vars_os|temp_dir)\b",
        "a test reads only variables it sets",
    ),
    (
        r"\buse\s[^;]*\benv\s*::\s*\{[^}]*\b(var|var_os|vars|vars_os|temp_dir)\b",
        "a test reads only variables it sets",
    ),
    (
        r"\buse\s[^;]*\benv\s*::\s*\*",
        "a test reads only variables it sets",
    ),
    (r"\benv\s+as\s", "a test reads only variables it sets"),
];

/// The workspace's source and test dirs, from the members its manifest
/// names: a package added to the workspace is checked too.
fn roots(manifest: &Path) -> Result<Vec<PathBuf>, String> {
    let path = manifest.join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let toml: toml::Table = text
        .parse()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let members = toml
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
        .ok_or_else(|| format!("{}: no [workspace] members", path.display()))?;
    Ok(members
        .iter()
        .filter_map(|member| member.as_str())
        .map(|member| manifest.join(member))
        .flat_map(|dir| [dir.join("src"), dir.join("tests")])
        .filter(|dir| dir.is_dir())
        .collect())
}

/// Where each rule matches in test code `code`, as `(line, rule's advice)`
/// with the line counted from 0 and none a `hermetic:` line's.
fn violations(text: &str, code: &str, regions: &[(usize, usize)]) -> Vec<(usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    // The names the file imports from `std::env` anywhere, production code
    // included: a test reaches one as `super::var(..)` or by `use super::*`,
    // and no `env::` spelling in the test shows it.
    let aliases = env_aliases(code);
    let alias_rules = (!aliases.is_empty()).then(|| {
        let names = aliases.join("|");
        [
            regex::Regex::new(&format!(r"\b({names})\s*\(")).unwrap(),
            regex::Regex::new(&format!(r"\buse\s[^;]*\b({names})\b")).unwrap(),
        ]
    });
    for &(start, end) in regions {
        let mut hits: Vec<(usize, String)> = Vec::new();
        for (rule, why) in RULES {
            let rule = regex::Regex::new(rule).unwrap();
            for hit in rule.find_iter(&code[start..end]) {
                hits.push((start + hit.start(), format!("`{}`: {why}", hit.as_str())));
            }
        }
        for rule in alias_rules.iter().flatten() {
            for hit in rule.find_iter(&code[start..end]) {
                let at = start + hit.start();
                let before = code[..at].trim_end();
                if before.ends_with('.') || before.ends_with("fn") {
                    continue;
                }
                hits.push((
                    at,
                    format!(
                        "`{}`: a name imported from std::env outside this test code; \
                         a test reads only variables it sets",
                        hit.as_str().trim_end_matches('(').trim()
                    ),
                ));
            }
        }
        for (at, what) in hits {
            let line = code[..at].matches('\n').count();
            let excused = lines[line].contains("hermetic:")
                || (line > 0 && lines[line - 1].contains("hermetic:"));
            if !excused {
                found.push((line, what));
            }
        }
    }
    found
}

/// The names `code` imports from `std::env` that read the host, as each is
/// called here: `use std::env::var;` gives `var`, `env::{vars_os as vo}`
/// gives `vo`, a glob gives all of them.
fn env_aliases(code: &str) -> Vec<String> {
    const READS: [&str; 5] = ["var", "var_os", "vars", "vars_os", "temp_dir"];
    let statement = regex::Regex::new(r"\buse\b[^;]*;").unwrap();
    let env = regex::Regex::new(r"\benv\b").unwrap();
    let glob = regex::Regex::new(r"\benv\s*::\s*\*").unwrap();
    let mut aliases: Vec<String> = Vec::new();
    for hit in statement.find_iter(code) {
        let text = hit.as_str();
        if !env.is_match(text) {
            continue;
        }
        for name in READS {
            if glob.is_match(text) {
                aliases.push(name.to_string());
            }
            let named = regex::Regex::new(&format!(r"\b{name}\b(\s+as\s+(\w+))?")).unwrap();
            for found in named.captures_iter(text) {
                let alias = found.get(2).map_or(name, |a| a.as_str());
                if alias != "_" {
                    aliases.push(alias.to_string());
                }
            }
        }
    }
    aliases.sort();
    aliases.dedup();
    aliases
}

/// The whole check on one source file: where it breaks a rule in its test
/// code, as `(line, advice)`. `whole` is a file that is test code whole.
/// In any other file the test code is what sits under a test attribute,
/// and a `#[test]` outside a `#[cfg(test)]` module is itself a violation:
/// the helpers beside it are no test attribute's, and would go unread.
fn scan(text: &str, whole: bool) -> Vec<(usize, String)> {
    let code = code_only(text);
    if whole {
        return violations(text, &code, &[(0, code.len())]);
    }
    let mut found = violations(text, &code, &test_regions(&code));
    let modules = item_regions(&code, cfg_test_modules(&code));
    for at in test_fn_attributes(&code) {
        if !modules.iter().any(|&(start, end)| at >= start && at < end) {
            let line = code[..at].matches('\n').count();
            found.push((
                line,
                "a #[test] outside a #[cfg(test)] module: put it in one, \
                 so the helpers it calls are checked too"
                    .to_string(),
            ));
        }
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension() == Some("rs".as_ref()) {
            out.push(path);
        }
    }
}

/// The source files that are test code whole: named `tests`, under a dir
/// so named, a module another file declares under `#[cfg(test)]` (by its
/// default path or a `#[path]`), every module a test-code file declares in
/// turn, and every file under a test module's dir.
fn test_files(files: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let read: Vec<(&PathBuf, String, String)> = files
        .iter()
        .map(|file| {
            let text = std::fs::read_to_string(file).unwrap();
            let code = code_only(&text);
            (file, text, code)
        })
        .collect();
    let own_dir = |file: &Path| {
        let stem = file.file_stem().unwrap().to_str().unwrap();
        if ["mod", "lib", "main"].contains(&stem) {
            file.parent().unwrap().to_path_buf()
        } else {
            file.with_extension("")
        }
    };
    // Each declared module as (declaring file, its file, under cfg(test)).
    let mut edges: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    let mut whole: Vec<PathBuf> = Vec::new();
    for (file, text, code) in &read {
        for decl in module_decls(text, code) {
            let child = match decl.path {
                Some(path) => normalize(&file.parent().unwrap().join(path)),
                None => {
                    // A module declared inside inline modules lives under their dirs.
                    let dir = decl.inline.iter().fold(own_dir(file), |dir, m| dir.join(m));
                    let flat = dir.join(format!("{}.rs", decl.name));
                    let nested = dir.join(&decl.name).join("mod.rs");
                    if files.contains(&nested) && !files.contains(&flat) {
                        nested
                    } else {
                        flat
                    }
                }
            };
            edges.push((file.to_path_buf(), child, decl.test));
        }
        let stem = file.file_stem().unwrap().to_str().unwrap();
        if stem == "tests" || file.components().any(|c| c.as_os_str() == "tests") {
            whole.push((*file).clone());
        }
    }
    loop {
        let before = whole.len();
        for (parent, child, test) in &edges {
            if (*test || whole.contains(parent)) && !whole.contains(child) {
                whole.push(child.clone());
            }
        }
        // A file under a test module's own dir is part of that module.
        let dirs: Vec<PathBuf> = whole.iter().map(|file| own_dir(file)).collect();
        for file in files {
            if !whole.contains(file) && dirs.iter().any(|dir| file.starts_with(dir)) {
                whole.push(file.clone());
            }
        }
        if whole.len() == before {
            return whole;
        }
    }
}

/// A module `mod name;` a file declares: the `#[path]` it names, and
/// whether a `#[cfg(test)]` sits among its attributes.
struct ModuleDecl {
    name: String,
    path: Option<String>,
    /// A `#[cfg(test)]` on the declaration or on an inline module around it.
    test: bool,
    /// The inline modules the declaration sits in, outermost first.
    inline: Vec<String>,
}

/// Every out-of-line module `text` declares, attributes in any order.
fn module_decls(text: &str, code: &str) -> Vec<ModuleDecl> {
    let decl =
        regex::Regex::new(r"((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?\bmod\s+(\w+)\s*;")
            .unwrap();
    let path = regex::Regex::new(r#"#\s*\[\s*path\s*=\s*"([^"]*)"\s*\]"#).unwrap();
    // Each inline `mod name { .. }` as (name, span, under cfg(test)).
    let inline_decl = regex::Regex::new(
        r"((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?\bmod\s+(\w+)\s*\{",
    )
    .unwrap();
    let inline: Vec<(String, (usize, usize), bool)> = inline_decl
        .captures_iter(code)
        .filter_map(|found| {
            let start = found.get(0).unwrap().start();
            let (_, end) = item_regions(code, vec![start]).pop()?;
            let test = !cfg_test_attributes(found.get(1).unwrap().as_str()).is_empty();
            Some((found[2].to_string(), (start, end), test))
        })
        .collect();
    decl.captures_iter(code)
        .map(|found| {
            let attrs = found.get(1).unwrap();
            // The code has its string literals blanked; the text has the path.
            let written = &text[attrs.range()];
            let at = found.get(0).unwrap().start();
            let around: Vec<_> = inline
                .iter()
                .filter(|(_, (start, end), _)| at > *start && at < *end)
                .collect();
            ModuleDecl {
                name: found[2].to_string(),
                path: path.captures(written).map(|p| p[1].to_string()),
                test: !cfg_test_attributes(attrs.as_str()).is_empty()
                    || around.iter().any(|(_, _, test)| *test),
                inline: around.iter().map(|(name, _, _)| name.clone()).collect(),
            }
        })
        .collect()
}

/// `path` with its `.` and `..` components resolved, with no file access.
fn normalize(path: &Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// Where the `#[cfg(test)]` attributes that sit on a `mod` item start: not
/// those on a `use`, a `fn` or an `impl`, which enclose no test module.
fn cfg_test_modules(code: &str) -> Vec<usize> {
    let module = regex::Regex::new(r"^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*[{;]").unwrap();
    cfg_test_attributes(code)
        .into_iter()
        .filter(|&at| module.is_match(&code[skip_attributes(code, at)..]))
        .collect()
}

/// The offset of the item the attribute at `at` sits on: past it and any
/// attribute that follows.
fn skip_attributes(code: &str, at: usize) -> usize {
    let bytes = code.as_bytes();
    let mut i = at;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'#') {
            return i;
        }
        let Some(open) = code[i..].find('[') else {
            return i;
        };
        let mut depth = 0usize;
        let mut end = bytes.len();
        for (n, c) in code[i + open..].char_indices() {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + open + n + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        i = end;
    }
}

/// Where each `#[cfg(test)]` (or `#[cfg(all(test, ...))]`) attribute
/// starts in `code`, with whitespace allowed wherever Rust allows it.
fn cfg_test_attributes(code: &str) -> Vec<usize> {
    let re = regex::Regex::new(r"#\s*\[\s*cfg\s*\(\s*(all\s*\(\s*)?test\b").unwrap();
    re.find_iter(code).map(|hit| hit.start()).collect()
}

/// Where each `#[test]` (or `#[tokio::test]`) attribute starts in `code`.
fn test_fn_attributes(code: &str) -> Vec<usize> {
    let re = regex::Regex::new(r"#\s*\[\s*(\w+\s*::\s*)*test\s*\]").unwrap();
    re.find_iter(code).map(|hit| hit.start()).collect()
}

/// The spans of `code` that are test code: the item under each test
/// attribute, a `cfg(test)` or a `#[test]`.
fn test_regions(code: &str) -> Vec<(usize, usize)> {
    let mut starts = cfg_test_attributes(code);
    starts.extend(test_fn_attributes(code));
    starts.sort_unstable();
    item_regions(code, starts)
}

/// The spans of `code` the items under the attributes at `starts` cover:
/// from the attribute to the brace that closes the item's body, or to the
/// `;` of an item without one, such as `mod tests;` or a `use`: an import
/// under `#[cfg(test)]` is test code, and what it names is read as such.
fn item_regions(code: &str, starts: Vec<usize>) -> Vec<(usize, usize)> {
    let mut regions: Vec<(usize, usize)> = Vec::new();
    for at in starts {
        if regions.iter().any(|&(start, end)| at >= start && at < end) {
            continue;
        }
        let after = at + 2;
        let Some(open) = code[after..].find(['{', ';']).map(|i| after + i) else {
            continue;
        };
        if &code[open..=open] == ";" {
            regions.push((at, open + 1));
            continue;
        }
        let mut depth = 0usize;
        for (i, c) in code[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        regions.push((at, open + i + 1));
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    regions
}

/// `text` with every comment and the inside of every string and char
/// literal turned to spaces, newlines kept: byte offsets and line numbers
/// stay those of `text`, and a brace or a rule in a literal is not code.
fn code_only(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for b in &mut out[from..to] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    };
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            let end = rest
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |n| i + n);
            blank(&mut out, i, end);
            i = end;
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j..].starts_with(b"/*") {
                    depth += 1;
                    j += 2;
                } else if bytes[j..].starts_with(b"*/") {
                    depth -= 1;
                    j += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            blank(&mut out, i, j);
            i = j;
        } else if (rest.starts_with(b"r\"") || rest.starts_with(b"r#") || rest.starts_with(b"br"))
            && (i == 0 || !is_ident(bytes[i - 1]))
            && raw_string_end(bytes, i).is_some()
        {
            let end = raw_string_end(bytes, i).unwrap();
            blank(&mut out, i + 1, end);
            i = end;
        } else if rest[0] == b'"' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'"' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            blank(&mut out, i + 1, j);
            i = j + 1;
        } else if rest[0] == b'\'' {
            // A char literal closes within a few bytes; a lifetime does not.
            let close = if rest.get(1) == Some(&b'\\') {
                rest.iter().skip(3).position(|&b| b == b'\'').map(|n| n + 3)
            } else {
                let width = text[i + 1..].chars().next().map_or(1, char::len_utf8);
                (rest.get(1 + width) == Some(&b'\'')).then_some(1 + width)
            };
            match close {
                Some(n) if n <= 12 => {
                    blank(&mut out, i + 1, i + n);
                    i += n + 1;
                }
                _ => i += 1,
            }
        } else {
            i += 1;
        }
    }
    // Only ASCII bytes were replaced, by ASCII, but a multi-byte char in
    // a literal is blanked a byte at a time.
    String::from_utf8_lossy(&out).into_owned()
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The end, one past the closing quote and hashes, of the raw string
/// literal starting at `i`, if one does.
fn raw_string_end(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i + if bytes[i] == b'b' { 2 } else { 1 };
    let hashes = bytes[j..].iter().take_while(|&&b| b == b'#').count();
    j += hashes;
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    let end = bytes[j + 1..]
        .windows(close.len())
        .position(|w| w == close.as_slice())?;
    Some(j + 1 + end + close.len())
}

#[cfg(test)]
mod tests;
