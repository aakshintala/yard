//! The two parts a ticket's body opens with, `## Problem` and `## After this`
//! (descriptions.md, section 2): the warning a filer gets about them, and the
//! check a split job's slices must pass at `yard job end`.
//!
//! Edit it for: A change to what either of the two checks asks of the parts.

use crate::service::console::{heading, section};

/// The most characters either part may hold before the filer is warned.
pub(crate) const PART_MAX: usize = 600;

/// The two parts, in the order they open a body.
const PARTS: [&str; 2] = ["Problem", "After this"];

/// What goes further down a body than its two parts.
const WHERE: &str = "file paths, function names, code and other detail go further down, \
                     under `## Done when` or a later part";

/// One warning line for each thing wrong with `body`'s two parts: a part
/// that is missing or blank, over [`PART_MAX`] characters, or holding code.
/// `whose` names the text the line is about. Nothing is refused for these.
pub(crate) fn warnings(whose: &str, body: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for part in PARTS {
        let warn = |what: String| format!("warning: {whose}: `## {part}` {what}");
        let Some(text) = section(body, part).filter(|text| !text.is_empty()) else {
            lines.push(warn(format!(
                "is missing: open with it, in plain words for the owner; {WHERE}"
            )));
            continue;
        };
        let length = text.chars().count();
        if length > PART_MAX {
            lines.push(warn(format!(
                "is {length} characters, over {PART_MAX}: keep it short; {WHERE}"
            )));
        }
        if let Some(found) = code_in(&text) {
            lines.push(warn(format!(
                "holds code ({found}): write it in plain words; {WHERE}"
            )));
        }
    }
    lines
}

/// Why `body` does not open with `## Problem` and then `## After this`, each
/// with text; `None` when it does. Length and code are [`warnings`]' to say.
pub(crate) fn opening_fault(body: &str) -> Option<String> {
    let mut headings = body.lines().filter(|line| heading(line).is_some());
    let first = body.lines().find(|line| !line.trim().is_empty());
    let [problem, after] = PARTS;
    if !first.is_some_and(|line| is_heading(line, problem)) {
        return Some(format!("it does not open with `## {problem}`"));
    }
    headings.next();
    if !headings.next().is_some_and(|line| is_heading(line, after)) {
        return Some(format!(
            "`## {after}` does not come next after `## {problem}`"
        ));
    }
    PARTS
        .into_iter()
        .find(|part| section(body, part).is_none_or(|text| text.is_empty()))
        .map(|part| format!("`## {part}` has no text"))
}

fn is_heading(line: &str, part: &str) -> bool {
    heading(line)
        .and_then(|text| text.strip_prefix("## "))
        .is_some_and(|title| title.trim().eq_ignore_ascii_case(part))
}

/// The first thing in `text` that reads as code: a backtick, or a word shaped
/// like a file path, a function or other name from code, or a command's flag.
/// A link is not code.
fn code_in(text: &str) -> Option<&str> {
    if text.contains('`') {
        return Some("a backtick");
    }
    text.split_whitespace()
        .map(|word| {
            word.trim_start_matches(['"', '\'', '(', '[', '*'])
                .trim_end_matches(['.', ',', ';', ':', '!', '?', '"', '\'', ']', '*'])
        })
        .find(|word| !word.contains("://") && (is_path(word) || is_name(word) || is_flag(word)))
}

/// A path: two or more `/` among letters, one at either end, one beside a
/// usual directory's name or before a file name with any extension, or a bare
/// file name with a source file's extension. "and/or" and a date are not.
fn is_path(word: &str) -> bool {
    const EXTENSIONS: [&str; 29] = [
        "rs", "md", "toml", "yaml", "yml", "json", "js", "ts", "tsx", "py", "sh", "sql", "css",
        "html", "swift", "lock", "c", "h", "cc", "cpp", "hpp", "go", "java", "kt", "rb", "jsx",
        "ini", "cfg", "conf",
    ];
    const DIRECTORIES: [&str; 16] = [
        "src", "bin", "lib", "docs", "tests", "config", "scripts", "briefs", "crates", "examples",
        "include", "vendor", "assets", "pkg", "cmd", ".github",
    ];
    let word = word.trim_end_matches(')');
    let lettered = word.chars().any(char::is_alphabetic);
    let slashed = word.len() > 1
        && (word.starts_with(['/', '~'])
            || word.starts_with("./")
            || word.ends_with('/')
            || word.matches('/').count() > 1);
    let path = word.split_once(':').map_or(word, |(path, _)| path);
    let file = path
        .rsplit_once('.')
        .is_some_and(|(stem, extension)| !stem.is_empty() && EXTENSIONS.contains(&extension));
    let relative = path.rsplit_once('/').is_some_and(|(_, last)| {
        // A stem of one letter is an abbreviation: "a.m./p.m.".
        let named = last.rsplit_once('.').is_some_and(|(stem, extension)| {
            stem.len() > 1 && extension.starts_with(char::is_alphabetic)
        });
        named || path.split('/').any(|part| DIRECTORIES.contains(&part))
    });
    lettered && (file || relative || (word.contains('/') && slashed))
}

/// `name()`, `a::b`, `snake_case` or `camelCase`. A camel-case word opens
/// with two small letters, so "iPhone" and "macOS" are not one.
fn is_name(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let snake = chars
        .windows(3)
        .any(|w| w[0].is_alphanumeric() && w[1] == '_' && w[2].is_alphanumeric());
    let small = chars.iter().take_while(|c| c.is_lowercase()).count();
    let camel = small >= 2
        && chars.get(small).is_some_and(|c| c.is_uppercase())
        && chars.get(small + 1).is_some_and(|c| c.is_lowercase());
    word.contains("()") || word.contains("::") || snake || camel
}

fn is_flag(word: &str) -> bool {
    word.strip_prefix("--")
        .is_some_and(|rest| rest.starts_with(char::is_alphabetic))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(problem: &str) -> String {
        format!(
            "## Problem\n\n{problem}\n\n## After this\n\nIt works.\n\n## Done when\n\n- [ ] x\n"
        )
    }

    #[test]
    fn plain_words_are_not_warned() {
        let plain = "The owner can't read it and/or gives up (2026/12/23). The iPhone and \
                     macOS apps, read/write, CI/CD, 24/7, 9 a.m./p.m., v1.2/v1.3, GitHub, ticket t-1494, e.g. a ticket(s) page at \
                     https://example.com/a/b — none of it is code.";
        assert_eq!(warnings("t-1", &body(plain)), Vec::<String>::new());
    }

    #[test]
    fn a_missing_long_or_coded_part_is_warned_by_name() {
        let missing = warnings("t-1", "## Problem\n\nIt breaks.\n");
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert!(missing[0].contains("t-1: `## After this` is missing"));
        assert!(warnings("t-1", &body(&"é".repeat(PART_MAX))).is_empty());
        let long = warnings("t-1", &body(&"é".repeat(PART_MAX + 1)));
        assert!(
            long[0].contains("`## Problem` is 601 characters"),
            "{long:?}"
        );
        for code in [
            "src/store/split.rs",
            "see split.rs:40",
            "yard/docs/design",
            "~/notes",
            "See src/main.c.",
            "src/main.go",
            "bin/worker",
            "src/bin",
            "config/settings.ini",
            "web/logo.svg",
            "(see main.go)",
            "file_slices",
            "parent_problem()",
            "Store::claim",
            "the newTicket call",
            "pass --body-file",
            "run `yard`",
        ] {
            let found = warnings("t-1", &body(code));
            assert_eq!(found.len(), 1, "{code}: {found:?}");
            assert!(found[0].contains("`## Problem` holds code"), "{found:?}");
            assert!(found[0].contains("under `## Done when`"), "{found:?}");
        }
    }

    #[test]
    fn a_slice_opens_with_both_parts_in_order() {
        assert_eq!(opening_fault(&body("It breaks in split.rs.")), None);
        for indent in [" ", "  ", "   "] {
            let indented = body("It breaks.").replace("## ", &format!("{indent}## "));
            assert_eq!(opening_fault(&indented), None, "{indented}");
            assert!(warnings("t-1", &indented).is_empty(), "{indented}");
        }
        for (text, names) in [
            ("## Done when\n\n- [ ] x", "open with `## Problem`"),
            (
                "Intro.\n\n## Problem\nx\n## After this\ny",
                "open with `## Problem`",
            ),
            (
                "## Problem\nx\n## Done when\n## After this\ny",
                "`## After this` does not",
            ),
            ("## Problem\nx", "`## After this` does not"),
            ("## Problem\n\n## After this\ny", "`## Problem` has no text"),
            (
                "  ## Problem\n\n  ## After this\ny",
                "`## Problem` has no text",
            ),
            (
                "    ## Problem\nx\n## After this\ny",
                "open with `## Problem`",
            ),
            (
                "## Problem\nx\n## After this\n",
                "`## After this` has no text",
            ),
        ] {
            let fault = opening_fault(text).unwrap_or_default();
            assert!(fault.contains(names), "{text}: {fault}");
        }
    }
}
