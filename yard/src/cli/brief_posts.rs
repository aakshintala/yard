use super::*;

/// Split a command line into words as a shell would for plain quoting:
/// single and double quotes group, a backslash escapes the next
/// character outside single quotes.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quote, mut started) =
        (Vec::new(), String::new(), None, false);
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
            "The body, in Markdown: a diagram, a table aligned by spaces or a command \
                 goes inside a ``` fence"
        ),
        "{text}"
    );
    let file = under("--text-file <TEXT_FILE>", "--reach");
    assert!(
        file.contains(
            "The body is Markdown: a diagram, a table aligned by spaces or a command \
                 goes inside a ``` fence"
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

/// Why `line` is refused: by the parser, or by the headline rules. A
/// body given by file is taken to be longer than one line.
fn check(line: &str) -> Result<(), String> {
    let words = words(line);
    let args = ["yard", "--config", "unused.toml"]
        .into_iter()
        .map(String::from)
        .chain(words.into_iter().skip(1));
    let cli = Cli::try_parse_from(args).map_err(|error| error.to_string())?;
    let Command::Post(PostArgs {
        from,
        kind,
        text,
        headline,
        ..
    }) = cli.command
    else {
        return Err("not a post".into());
    };
    let body = text.unwrap_or_else(|| "a body\nread from a file".into());
    crate::store::post_headline(&from, kind, &body, headline.as_deref()).map(|_| ())
}

#[test]
fn every_post_command_in_the_briefs_passes_the_parser_and_the_headline_rules() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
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
    assert_eq!(lines.len(), 4, "{lines:#?}");
    // The headline example, a team decision, a ratification, and a
    // question to the owner.
    assert!(lines[0].contains("--kind reply --reply-to 41 --headline"));
    assert!(lines[1].contains("--to flywheel --kind decision --headline"));
    assert!(lines[2].contains("--kind reply --reply-to 88 --text \"RATIFIED P-88\""));
    assert!(lines[3].contains("--to owner --kind question"));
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

/// The rehearsal's two post commands (INSTALL.md, "Rehearsing the
/// switch") pass the parser and the headline rules, with a body that
/// runs past one line, and the first opens a topic the second replies
/// to: a `report` opens none, and a reply to it is refused.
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
    assert!(lines[0].contains("--kind note"), "{}", lines[0]);
    assert!(
        lines[1].contains("--kind reply --reply-to 7"),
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
        .find(|line| line.starts_with("| `reply` |"))
        .unwrap();
    assert!(reply_row.contains("`--quiet`") && reply_row.contains("\"no objection\""));
    assert!(reply_row.contains("Never on a ratification"), "{reply_row}");
    assert!(activation.contains("You keep no state of your own."));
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
fn the_activation_preamble_says_when_to_post_quiet_and_what_a_reply_must_ask() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/activation.md");
    let activation = std::fs::read_to_string(path).unwrap();
    let replies = activation.split("## Replies\n\n").nth(1).unwrap();
    let lines: Vec<&str> = replies
        .lines()
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(lines[0].starts_with("Do not acknowledge.") && lines[0].contains("`--quiet`"));
    assert!(
        lines[1].contains("starts the role it goes to") && lines[1].contains("one question")
    );
    assert!(lines[2].starts_with("A reply that gives what someone asked for is never quiet"));
}

#[test]
fn a_post_command_after_a_list_marker_or_shell_prefix_is_found_and_checked() {
    let bare = "yard post --from surveyor --kind note --text-file reply.md";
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
        assert!(check(found[0]).unwrap_err().contains("--headline"));
    }
    assert!(post_lines("Pass `--headline` to `yard post`.").is_empty());
}

#[test]
fn the_check_refuses_a_post_with_no_headline_or_a_bad_one() {
    let no_headline = "yard post --from surveyor --to owner --kind note --text-file n.md";
    assert!(check(no_headline).unwrap_err().contains("--headline"));
    let two_lines = format!("{no_headline} --headline 'one\ntwo'");
    assert!(check(&two_lines).unwrap_err().contains("newline"));
    let short = r#"yard post --from surveyor --to owner --kind note --text "Merged it""#;
    assert_eq!(check(short), Ok(()));
    assert!(check("yard post --from surveyor --kind nonsense --text x").is_err());
    assert_eq!(words(r#"a "b c" 'd\e' f\ g"#), ["a", "b c", "d\\e", "f g"]);
}
