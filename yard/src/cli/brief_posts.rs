//! Tests that every `yard post` command written in `briefs/` and the install
//! documents parses and passes the rules on a body (console-api.md, Headlines),
//! and that the post help says how to write one.
//!
//! Edit it for: A new rule a brief's post command must pass.

use super::*;

/// Split a command line into words as a shell would for plain quoting:
/// single and double quotes group, a backslash escapes the next
/// character outside single quotes.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, ' ' | '\t') => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, '\'' | '"') => (quote, started) = (Some(c), true),
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => word.push(c),
            (_, '\\') => word.extend(chars.next()),
            (_, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    assert!(quote.is_none(), "unclosed quote in: {line}");
    if started {
        words.push(word);
    }
    words
}

/// The `yard post` commands in `text`: from `yard post ` to the end of
/// each line that holds it, whatever precedes it (a list marker, `$ `,
/// a backtick, `then`), less a closing backtick.
fn post_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.find("yard post ").map(|at| &line[at..]))
        .map(|command| command.trim().trim_end_matches('`'))
        .collect()
}

#[test]
fn the_post_help_says_the_body_is_markdown_and_to_fence_a_diagram() {
    let mut root = Cli::command();
    let help = root
        .find_subcommand_mut("post")
        .unwrap()
        .render_long_help()
        .to_string();
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    // Each option carries its own sentence: the one before the next
    // option's name starts, so a sentence on the wrong option fails.
    let under = |option: &str, next: &str| {
        let start = help
            .find(option)
            .unwrap_or_else(|| panic!("{option}: {help}"));
        let tail = &help[start + option.len()..];
        let end = tail.find(next).unwrap_or(tail.len());
        tail[..end].to_string()
    };
    let text = under("--text <TEXT>", "--text-file <TEXT_FILE>");
    assert!(
        text.contains(
            "The body, in Markdown, not blank. Open with the point in a normal \
                 sentence; write no title or heading line above the message. A diagram, \
                 a table aligned by spaces or a command goes inside a ``` fence"
        ),
        "{text}"
    );
    let file = under("--text-file <TEXT_FILE>", "--reach");
    assert!(
        file.contains(
            "The body is Markdown, not blank. Open with the point in a normal \
                 sentence; write no title or heading line above the message. A diagram, \
                 a table aligned by spaces or a command goes inside a ``` fence"
        ),
        "{file}"
    );
}

#[test]
fn plain_text_layout_is_warned_outside_a_fence_a_list_and_a_table() {
    let warned = |body: &str| plain_text_layout(body);
    // An indented aligned line, named by its number and first 40 characters.
    let note = warned("Here is the plan:\n  build   ->   merge\n").unwrap();
    assert!(note.starts_with("line 2 "), "{note}");
    assert!(note.contains("\"  build   ->   merge\""), "{note}");
    assert!(note.contains("put it inside a ``` fence"), "{note}");
    // A run of three spaces inside a line.
    let note = warned("one\nname   state   age\n").unwrap();
    assert!(note.starts_with("line 2 "), "{note}");
    // Only the first 40 characters are named.
    let long = format!("  {}", "─".repeat(65));
    let note = warned(&long).unwrap();
    assert!(
        note.contains(&format!("\"  {}\"", "─".repeat(38))),
        "{note}"
    );
    // A lone CR ends a line in Markdown.
    assert!(warned("intro\r  continuation").is_some());
    // A tab-only line is blank: it does not end a list.
    assert_eq!(warned("- item\n\t\n  continuation\n"), None);
    // A four-space block with no list above it.
    assert!(warned("Run this:\n\n    cargo test\n").is_some());
    // The same lines inside a fence, of backticks or tildes, are not judged.
    assert_eq!(
        warned("Here:\n```\n  build   ->   merge\nname   state\n```\n"),
        None
    );
    assert_eq!(warned("Here:\n~~~\n  build   ->   merge\n~~~\n"), None);
    // An unclosed fence runs to the end.
    assert_eq!(warned("```\n  a   b\n"), None);
    // A backtick fence is not closed by tildes.
    assert!(warned("```\n~~~\n```\n  a   b\n").is_some());
    // A nested list, and a continuation paragraph after a blank line.
    assert_eq!(
        warned(
            "- one\n  - nested\n    more of nested\n\n  a paragraph of one\n1) two\n   3. three\nEnd.\n"
        ),
        None
    );
    // An unindented fence ends the list: the line after it is not a continuation.
    assert!(warned("- item\n```\ncode\n```\n  continuation\n").is_some());
    // An indented fence stays in the list.
    assert_eq!(
        warned("- item\n  ```\n  code\n  ```\n  continuation\n"),
        None
    );
    // The excerpt keeps trailing spaces within the first 40 characters.
    assert!(
        warned("x\n  diagram  \n")
            .unwrap()
            .contains("\"  diagram  \"")
    );
    // A non-indented line ends the list.
    assert!(warned("- one\nEnd.\n  indented\n").is_some());
    // The run rule applies inside a list.
    assert!(warned("- name   state\n").is_some());
    // A table row with padded cells.
    assert_eq!(
        warned("| name   | state   |\n|--------|---------|\n| a      | b       |\n"),
        None
    );
    // Leading and trailing spaces are not a run; a tab is not a space.
    assert_eq!(warned("Done.   \n\ta\tb\t\tc\n"), None);
    // A plain body.
    assert_eq!(
        warned("The merge is safe.\n\nThe check failed on a flake."),
        None
    );
}

/// Why `line` is refused: by the parser, for a blank body, or for a
/// question's title. A body given by file is taken to be a plain one.
fn check(line: &str) -> Result<(), String> {
    let words = words(line);
    let args = ["yard", "--config", "unused.toml"]
        .into_iter()
        .map(String::from)
        .chain(words.into_iter().skip(1));
    let cli = Cli::try_parse_from(args).map_err(|error| error.to_string())?;
    let Command::Post(PostArgs { kind, text, .. }) = cli.command else {
        return Err("not a post".into());
    };
    let body = text.unwrap_or_else(|| "A body read from a file.".into());
    if body.trim().is_empty() {
        return Err("the body is blank".into());
    }
    match kind {
        PostKind::Question => crate::store::check_question_title(&body),
        _ => Ok(()),
    }
}

#[test]
fn every_post_command_in_the_briefs_passes_the_parser_and_the_body_rules() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for line in post_lines(&text) {
            if let Err(why) = check(line) {
                panic!("{}: {line}\n{why}", path.display());
            }
            checked += 1;
        }
    }
    // The activation preamble's examples are among them.
    assert!(checked >= 3);
    let activation = std::fs::read_to_string(dir.join("activation.md")).unwrap();
    let lines = post_lines(&activation);
    // The one example left is a ratification; none passes `--headline`,
    // which is gone. The other post examples went with the length rule
    // (t-1414), whose shape Commands and "What you post" give.
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("--kind post --reply-to 88 --text \"RATIFIED P-88\""));
    assert!(lines.iter().all(|line| !line.contains("--headline")));
    assert!(!activation.contains("yard close"));
    // Every kind an example uses has a row in "What you post".
    for line in lines {
        let kind = words(line)
            .windows(2)
            .find(|pair| pair[0] == "--kind")
            .map(|pair| pair[1].clone())
            .unwrap();
        assert!(activation.contains(&format!("| `{kind}` |")), "{kind}");
    }
}

/// Every activation runs as one user, so a post's text is written under its
/// own `$TMPDIR`, and a write that fails stops the post (t-1691).
#[test]
fn a_brief_that_posts_from_a_file_writes_it_under_tmpdir_and_joins_the_two() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for name in [
        "activation.md",
        "status.md",
        "standup.md",
        "cards.md",
        "improve.md",
    ] {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(text.contains("under `$TMPDIR`"), "{name}");
        assert!(text.contains("`&&`"), "{name}");
        for line in post_lines(&text) {
            let words = words(line);
            for pair in words.windows(2) {
                if ["--text-file", "--card"].contains(&pair[0].as_str()) {
                    let file = &pair[1];
                    assert!(
                        file == "-" || file.starts_with("$TMPDIR/"),
                        "{name}: {line}"
                    );
                }
            }
        }
    }
}

/// The rehearsal's two post commands (INSTALL.md, "Rehearsing the
/// switch") pass the parser and the body rules, and the first opens
/// a topic the second replies to.
#[test]
fn the_install_documents_rehearsal_posts_pass_the_parser_and_open_a_topic() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md");
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<String> = post_lines(&text)
        .into_iter()
        .map(|line| {
            line.replace("<role>", "surveyor")
                .replace("<owner>/<name>", "example/widgets")
                .replace("<ticket>", "t-167")
                .replace("<post id>", "7")
                .replace("$scratch", "/tmp/scratch")
        })
        .collect();
    assert_eq!(lines.len(), 2, "{lines:#?}");
    for line in &lines {
        if let Err(why) = check(line) {
            panic!("{line}\n{why}");
        }
    }
    assert!(lines[0].contains("--kind post --ticket"), "{}", lines[0]);
    assert!(
        lines[1].contains("--kind post --reply-to 7"),
        "{}",
        lines[1]
    );
}

#[test]
fn the_activation_preamble_says_how_to_ratify_cite_a_commit_and_ask_the_owner() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/activation.md");
    let activation = std::fs::read_to_string(path).unwrap();
    let reply_row = activation
        .lines()
        .find(|line| line.starts_with("| `post` |"))
        .unwrap();
    assert!(
        reply_row.contains("every subscriber gets it"),
        "{reply_row}"
    );
    assert!(activation.contains("You keep no state of your own."));
    // How a post opens, with one example of each (t-1489).
    for said in [
        "Open with the point in a normal sentence",
        "no title or heading line above it",
        "Good: \"",
        "Bad: \"",
    ] {
        assert!(activation.contains(said), "{said}");
    }
    assert!(!activation.contains("headline"));
    for said in [
        "the authority file above",
        "`RATIFIED <decision id>`",
        "`OBJECTION <decision id>`",
        "a role never ratifies its own decision, and a lane never ratifies",
        "`Read at <sha>.`, the first 12 hex characters",
        "`path@<sha>`",
        "`Read at: none.`",
        "## Questions to the owner",
        "One question per post",
    ] {
        assert!(activation.contains(said), "{said}");
    }
    let json = activation.split("```json\n").nth(1).unwrap();
    let json = &json[..json.find("```").unwrap()];
    let question = crate::store::QuestionBody::parse(json).unwrap();
    assert!(question.options.len() >= 2 && !question.recommendation.is_empty());
    // Each option is argued in its body's prose; the example asks for no for or against (ticket 58).
    question.check_options().unwrap();
    assert!(
        question
            .options
            .iter()
            .all(|o| !o.body.is_empty() && o.for_.is_none() && o.against.is_none())
    );
    assert!(!activation.contains("`for` and `against`"));
}

#[test]
fn a_post_command_after_a_list_marker_or_shell_prefix_is_found_and_checked() {
    let bare = "yard post --from surveyor --kind post --text-file reply.md";
    for line in [
        format!("- {bare}"),
        format!("* `{bare}`"),
        format!("1. {bare}"),
        format!("$ {bare}"),
        format!("  > {bare}"),
        format!("then {bare}"),
    ] {
        let found = post_lines(&line);
        assert_eq!(found, [bare], "{line}");
        assert_eq!(check(found[0]), Ok(()));
    }
    assert!(post_lines("Pass `--text` to `yard post`.").is_empty());
}

#[test]
fn the_check_refuses_a_blank_body_a_long_question_title_and_retired_words() {
    let short = r#"yard post --from surveyor --to owner --kind post --text "Merged it""#;
    assert_eq!(check(short), Ok(()));
    let long = format!(
        "yard post --from surveyor --to owner --kind post --text '{}'",
        "x".repeat(141)
    );
    assert_eq!(check(&long), Ok(()));
    let blank = r#"yard post --from surveyor --to owner --kind post --text " ""#;
    assert!(check(blank).unwrap_err().contains("blank"));
    let question = format!(
        "yard post --from surveyor --to owner --kind question --text '{}'",
        serde_json::json!({
            "topic": "t", "keep_list": false, "title": "t".repeat(141),
            "context": [], "options": [], "recommendation": "r"
        })
    );
    assert!(check(&question).unwrap_err().contains("140 bytes"));
    let gone = "yard post --from surveyor --kind post --headline h --text x";
    assert!(check(gone).is_err());
    for kind in ["note", "reply", "report", "action", "closed"] {
        let old = format!("yard post --from surveyor --kind {kind} --text x");
        assert!(check(&old).is_err(), "{kind}");
    }
    assert!(check("yard post --from surveyor --kind nonsense --text x").is_err());
    assert_eq!(words(r#"a "b c" 'd\e' f\ g"#), ["a", "b c", "d\\e", "f g"]);
}

#[test]
fn the_owner_enrol_help_names_the_app_sheet_and_the_console_page() {
    let mut root = Cli::command();
    let help = root
        .find_subcommand_mut("owner")
        .unwrap()
        .find_subcommand_mut("enroll")
        .unwrap()
        .render_long_help()
        .to_string();
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        help.contains(
            "enrols one passkey: in the Yard app's \"Enrol with a code\" sheet, or on the console's /enrol page"
        ),
        "{help}"
    );
}
