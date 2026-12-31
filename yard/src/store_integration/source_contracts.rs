//! Application brief contracts and source scans, kept outside storage.
//! Edit for the briefs and application-source invariants checked here.

use crate::ports::job_runner::JobOutput;
use crate::store::MAX_FORM_BYTES;
use crate::store::reviewer_forms::{faults, review_output};
use serde_json::Value;

#[test]
fn every_job_form_brief_states_the_actual_size_limit() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let limit = format!("{},{:03}", MAX_FORM_BYTES / 1000, MAX_FORM_BYTES % 1000);
    let sentence = format!("must be at most {limit} bytes");
    for name in [
        "build",
        "fix",
        "questions",
        "diagnose",
        "plan",
        "plan-verify",
        "merge",
        "repair",
        "review",
        "review-behaviour",
        "review-merge",
        "verify",
    ] {
        let path = root.join("briefs").join(format!("{name}.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&sentence),
            "{}: missing {sentence}",
            path.display()
        );
    }
}
/// Every review brief defines the two severities as the ticket does, and
/// its example form, with a blocking finding and a note, parses into one
/// finding and one note (review-rounds.md, section 1j).
#[test]
fn the_review_briefs_define_the_two_severities() {
    let blocks = "- `blocks`: the change breaks something it claims or touches, loses data, \
            opens a security hole, or has a claim for which no test, at any layer, would fail if the claim were false.";
    let note = "- `note`: anything else (naming, structure, style, a better way).";
    for brief in ["review", "review-behaviour", "review-merge"] {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{brief}.md"));
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains(blocks), "{brief}");
        assert!(text.contains(note), "{brief}");
        assert!(
            text.contains("A finding with no severity counts as blocking."),
            "{brief}"
        );
        let example = text
            .split("```json\n")
            .nth(1)
            .and_then(|rest| rest.split("\n```").next())
            .unwrap();
        let form: Value = serde_json::from_str(example).unwrap();
        assert!(
            faults("review", "findings", &form, &[]).is_empty(),
            "{brief}"
        );
        match review_output(&form).unwrap() {
            JobOutput::Review {
                findings, notes, ..
            } => assert_eq!((findings.len(), notes.len()), (1, 1), "{brief}"),
            other => panic!("{other:?}"),
        }
    }
}
/// Every file under `dir`, recursively.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            // Third-party files: fonts, vendored code.
            if path.file_name().is_some_and(|name| {
                ["node_modules", "fonts", "vendor"].contains(&name.to_str().unwrap_or(""))
            }) {
                continue;
            }
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// The files under `dirs` (relative to the crate) whose text holds `word`
/// as a whole word, any case.
fn naming(dirs: &[&str], word: &str) -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let word = word.to_lowercase();
    dirs.iter()
        .flat_map(|dir| files(&root.join(dir)))
        .filter(|path| {
            let Ok(text) = std::fs::read_to_string(path) else {
                return false;
            };
            text.to_lowercase()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|token| token == word)
        })
        .collect()
}

#[test]
fn no_code_or_page_names_a_goal() {
    // Spelt in two halves so this file does not name it.
    let word = ["go", "al"].concat();
    assert_eq!(
        naming(&["src", "store/src", "console"], &word),
        Vec::<std::path::PathBuf>::new()
    );
    let plural = ["go", "als"].concat();
    assert_eq!(
        naming(&["src", "store/src", "console"], &plural),
        Vec::<std::path::PathBuf>::new()
    );
}

/// Whether `text` holds `word` as a whole word, any case.
fn names(text: &str, word: &str) -> bool {
    let word = word.to_lowercase();
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|token| token == word)
}

/// The production code in a dispatcher file at `relative` (to the crate):
/// none for a file under a `tests` directory, and the rest without its
/// `#[cfg(test)]` items. Tests' fixtures may name what production must not,
/// such as a GitHub job's runner labels.
fn production_text(relative: &std::path::Path, text: &str) -> Option<String> {
    if relative
        .components()
        .any(|part| part.as_os_str() == "tests")
    {
        return None;
    }
    let mut kept = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() != "#[cfg(test)]" {
            kept.push(line);
            continue;
        }
        // The item the attribute gates, rustfmt'd: more attributes, then
        // lines up to one that closes it. A one-line item ends in `;` or
        // `}`; otherwise the close is a line at the attribute's indent that
        // starts with `}`, or with `)` or `]` and ends in `;`.
        let indent = &line[..line.len() - line.trim_start().len()];
        let mut first = true;
        for inner in lines.by_ref() {
            let trimmed = inner.trim_end();
            if first && inner.trim_start().starts_with("#[") {
                continue;
            }
            let at_indent = trimmed.strip_prefix(indent).filter(|r| !r.starts_with(' '));
            let closes = at_indent.is_some_and(|rest| {
                rest.starts_with('}')
                    || ((rest.starts_with(')') || rest.starts_with(']')) && rest.ends_with(';'))
            });
            if closes || (first && (trimmed.ends_with(';') || trimmed.ends_with('}'))) {
                break;
            }
            first = false;
        }
    }
    Some(kept.join("\n"))
}

#[test]
fn no_dispatcher_path_reads_a_label() {
    // The dispatcher never reads a ticket's labels: milestones decide. The
    // one exception is placement by a repo's `host_for_label` (worker.md
    // section 6), which picks a host, not an order, and is kept to
    // `dispatcher/kinds.rs`.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let placement_by_label = root.join("src/dispatcher/kinds.rs");
    let mut paths = files(&root.join("src/dispatcher"));
    paths.retain(|path| *path != placement_by_label);
    paths.push(root.join("src/dispatcher.rs"));
    let found: Vec<_> = paths
        .into_iter()
        .filter(|path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let relative = path.strip_prefix(root).unwrap();
            // dispatcher.rs is held to any `labels` in its text, as before.
            let strict = relative == std::path::Path::new("src/dispatcher.rs");
            production_text(relative, &text).is_some_and(|code| {
                names(&code, "labels") || (strict && code.to_lowercase().contains("labels"))
            })
        })
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_label_scan_skips_test_fixtures_but_not_production_code() {
    let fixture = r#"{"labels": ["ubuntu-latest"]}"#;
    let under_tests = std::path::Path::new("src/dispatcher/tests/main_read.rs");
    assert_eq!(production_text(under_tests, fixture), None);

    let file = std::path::Path::new("src/dispatcher/builds.rs");
    let gated = "fn run() {}\n\n#[cfg(test)]\nmod tests {\n    fn f() {\n        let labels = 1;\n    }\n}\n\nfn after() {}\n";
    let code = production_text(file, gated).unwrap();
    assert!(!names(&code, "labels"), "{code}");
    assert!(code.contains("fn after()"), "{code}");

    let one_line = "#[cfg(test)]\nuse labels;\nfn run() {}\n";
    assert!(!names(&production_text(file, one_line).unwrap(), "labels"));

    // Multiline gated items end where they close, not at the next bare `}`.
    let tail = "fn read(t: &Ticket) -> usize {\n    t.labels.len()\n}\n";
    for gated in [
        "#[cfg(test)]\nuse crate::{\n    Foo,\n};\n",
        "#[cfg(test)]\nconst F: Foo = Foo {\n    labels: 1,\n};\n",
        "#[cfg(test)]\n#[allow(dead_code)]\nmod fixtures {\n    fn f() { let labels = 1; }\n}\n",
        "#[cfg(test)]\nfn f(\n    labels: u8,\n) -> u8 {\n    labels\n}\n",
        "#[cfg(test)]\nconst G: Foo = make(\n    labels,\n);\n",
    ] {
        let code = production_text(file, &format!("{gated}{tail}")).unwrap();
        assert!(code.contains("t.labels"), "{gated}: {code}");
        assert_eq!(code.matches("labels").count(), 1, "{gated}: {code}");
    }

    let production = "fn read(ticket: &Ticket) -> usize {\n    ticket.labels.len()\n}\n";
    assert!(names(&production_text(file, production).unwrap(), "labels"));
    let top = std::path::Path::new("src/dispatcher.rs");
    assert!(names(&production_text(top, production).unwrap(), "labels"));
}
