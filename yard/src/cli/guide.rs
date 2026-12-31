//! On-demand role guides, available without a store or service.
//!
//! Edit it for: the topics, their guidance and pointers on refused posts.

use super::{Cli, CliError, Output, PostKind, StoreError};

const GUIDANCE: &str = include_str!("../../briefs/guides.md");
const CARDS: &str = include_str!("../../briefs/cards.md");
const TOPICS: &[(&str, &str)] = &[
    (
        "question",
        "Questions to the owner, keep-list approval and cards",
    ),
    (
        "commands",
        "Command forms and what the everyday commands do",
    ),
    ("decision", "Decisions, reach and ratification"),
    ("query", "Querying the store and its tables"),
    ("lesson", "Lessons and what not to record as one"),
    ("channel", "Channels, their threads and how to post"),
    ("merge", "Merge holds and approvals"),
    ("flake", "Flaky checks and their records"),
    ("release", "Release and deployment guidance"),
];

fn section(start: &str, end: &str) -> Result<&'static str, CliError> {
    let text = GUIDANCE
        .split_once(start)
        .ok_or_else(|| CliError::Service(format!("guide is missing heading {start}")))?
        .1;
    Ok(text
        .split_once(end)
        .ok_or_else(|| CliError::Service(format!("guide is missing heading {end}")))?
        .0
        .trim())
}

fn forms(commands: &[&[&str]]) -> Result<String, CliError> {
    let mut result = String::new();
    for path in commands {
        let mut command = Cli::command();
        for name in *path {
            command = command
                .find_subcommand(name)
                .ok_or_else(|| {
                    CliError::Service(format!(
                        "guide names unknown command: yard {}",
                        path.join(" ")
                    ))
                })?
                .clone();
        }
        command = command.bin_name(format!("yard {}", path.join(" ")));
        let usage = command.render_usage().to_string();
        result.push_str(&format!("\n{}\n", usage.trim()));
    }
    Ok(result)
}

pub(super) fn show(topic: Option<&str>) -> Result<Output, CliError> {
    let Some(topic) = topic else {
        let text = TOPICS
            .iter()
            .map(|(name, description)| format!("{name} — {description}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Output::new(TOPICS, text);
    };
    let (text, commands): (String, &[&[&str]]) = match topic {
        "question" => (format!("## Questions to the owner\n{}\n\n## Cards\n{}\n\n{}", section("## Questions to the owner", "## Cards")?, section("## Cards", "## What is not a lesson")?, CARDS), &[&["post"], &["card", "check"], &["decision", "record"]]),
        "decision" => (format!("## Deciding as a team\n{}\n\nThe authority file overrides older guidance and charters. See yard/docs/design/roles.md for the current rules.", section("## Deciding as a team", "## Questions to the owner")?), &[&["post"], &["decision", "record"], &["answer"], &["settle"]]),
        "query" => (format!("## Looking things up\n{}\n\nUse `yard query --schema` for the current tables and columns.", section("## Looking things up", "## Posting")?), &[&["query"]]),
        "commands" => (
            format!(
                "## Commands\n{}\n\n## Journal\n{}\n\n## Forms\nEach starts `yard`:\n{}",
                section("## Commands\n", "## Journal")?,
                section("## Journal", "## End")?,
                super::command_forms::lines().map_err(CliError::Service)?.join("\n")
            ),
            &[&["activation", "end"], &["activation", "hand-up"], &["job", "run"]],
        ),
        "lesson" => (format!("## Lessons\n{}\nA lesson is a fact about what a role should do differently, supported by evidence. Changes are proposed and take effect through the stand-up.", section("## What is not a lesson", "## Looking things up")?), &[&["lesson", "add"], &["lesson", "list"], &["lesson", "rescope"], &["lesson", "retire"]]),
        "channel" => (format!("## Posting\n{}\n\nChannels may hold keyed threads. See yard/docs/design/console-api.md for the channel rules.", section("## Posting", "## Commands\n")?), &[&["work", "open"], &["work", "list"], &["work", "edit"], &["topic"]]),
        "merge" => ("A merge hold waits for its named event and clears itself. A second-review approval counts only while its role is the repo's current role. It carries to a new head only when every later first-parent commit is a merge of main onto the one before and the PR diff against where it left main is byte-identical to the approved head's; a commit the clone cannot read carries nothing. Any other change needs a new approval. See yard/docs/design/move.md section 10, yard/docs/design/pipeline.md and yard/docs/design/repo-policy.md.".into(), &[&["ticket", "hold"], &["approve"], &["unpark"]]),
        "flake" => ("A flake claim is not a record on its own: CI must pass on the rerun. List recorded flaky tests with `yard flake list`; investigate recurring failures rather than weakening checks. The flake rules are in yard/docs/design/ci-throughput.md, yard/docs/design/repos.md and yard/briefs/fix-ci.md.".into(), &[&["flake", "list"], &["search"]]),
        "release" => ("The release design and its gates are in yard/docs/design/release.md; it marks unbuilt work and open decisions. Yard's own install deploys passing main independently of published releases. Check deployment status before acting.".into(), &[&["deploy", "status"], &["deploy", "pick"]]),
        _ => return Err(CliError::Usage(format!("unknown guide {topic:?}; run `yard guide` to list topics"))),
    };
    let examples = match topic {
        "question" => {
            "`yard post --from <role> --to owner --kind question [--reply-to <id> --seen <id>] --text '<JSON>' [--card <file>]`\nAsk in the thread the question is about, with `--reply-to`; leave it out only when the subject has no thread.\n`yard card check <file>`\nFor an outside GitHub issue or comment, use `yard outside ask`, with `--reply-to` in the same way; yard posts the unchanged draft once on the owner's Post it approval, or supplies a manual fallback when the optional key is absent or rejected."
        }
        "decision" => {
            "`yard post --from <role> --to <role> --kind decision --ticket <id> --text <text> [--major]`\n`yard post --from <role> --to <role> --kind decision --reach repo --repo <owner/name> --doc <path> --text <text>`"
        }
        "commands" => "`yard activation end --settled --why <line>`",
        "query" => "`yard query \"SELECT id, title FROM tickets\"`\n`yard query --schema`",
        "lesson" => {
            "`yard lesson add --role <role> --kind <command|quirk|fact> --scope <scope> --evidence <id> --text <text>`\n`yard lesson list --role <role> [--subject <subject>]`"
        }
        "channel" => {
            "`yard work open --name <name> --slug <slug> --scope <scope>`\n`yard topic place <post> --work <slug> [--by <role>]`"
        }
        "merge" => {
            "`yard ticket hold <ticket> --merge-only --why <reason> --until <trigger> --by <role>`\n`yard approve <ticket> --head <full-sha> [--by <role>]`"
        }
        "flake" => "`yard flake list`\n`yard search flake --kind decision`",
        "release" => "`yard deploy status`\n`yard deploy pick`",
        _ => unreachable!(),
    };
    let text = format!(
        "{text}\n\n## Command forms\n{examples}\n{}",
        forms(commands)?
    );
    Output::new(serde_json::json!({"topic": topic, "guidance": text}), text)
}

/// Keep the refusal kind and its exit code; stale posts return an Output
/// instead of an error and need their pointer in its notes.
pub(super) fn post_result(
    kind: PostKind,
    result: Result<Output, CliError>,
) -> Result<Output, CliError> {
    post_result_with(kind, result, true)
}

// Do not hide store error variants from yardd's protocol and callers.
pub(super) fn post_result_store(
    kind: PostKind,
    result: Result<Output, CliError>,
) -> Result<Output, CliError> {
    post_result_with(kind, result, false)
}

fn post_result_with(
    kind: PostKind,
    result: Result<Output, CliError>,
    client: bool,
) -> Result<Output, CliError> {
    let topic = match kind {
        PostKind::Question => "question",
        PostKind::Decision => "decision",
        _ => return result,
    };
    let hint = format!("See `yard guide {topic}`.");
    match result {
        Ok(mut output) if output.code != 0 => {
            if !output.notes.contains(&hint) {
                output.notes.push(hint);
            }
            Ok(output)
        }
        Err(error) if error.to_string().contains(&hint) => Err(error),
        Err(CliError::Usage(text)) => Err(CliError::Usage(format!("{text}\n{hint}"))),
        Err(CliError::Store(StoreError::Board(text))) => Err(CliError::Store(StoreError::Board(
            format!("{text}\n{hint}"),
        ))),
        Err(CliError::Service(text)) => Err(CliError::Service(format!("{text}\n{hint}"))),
        Err(source) if client => Err(CliError::GuideRefusal {
            source: Box::new(source),
            topic,
        }),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_guide_headings_and_commands_return_errors() {
        assert!(
            section("missing heading", "## End")
                .unwrap_err()
                .to_string()
                .contains("missing heading")
        );
        assert!(
            section("## Cards", "missing ending")
                .unwrap_err()
                .to_string()
                .contains("missing ending")
        );
        assert!(
            forms(&[&["missing-command"]])
                .unwrap_err()
                .to_string()
                .contains("missing-command")
        );
    }

    #[test]
    fn guides_list_and_show_without_a_service() {
        let list = show(None).unwrap();
        let expected = [
            ("question", "keep-list", "yard card check"),
            ("commands", "Threads never close", "yard job run"),
            ("decision", "ratifies", "yard post"),
            ("query", "tickets(id", "yard query --schema"),
            ("lesson", "supported by evidence", "yard lesson add"),
            ("channel", "keyed threads", "yard work open"),
            ("merge", "byte-identical", "yard approve"),
            ("flake", "CI must pass", "yard flake list"),
            ("release", "unbuilt work", "yard deploy status"),
        ];
        let names: Vec<_> = list
            .text
            .lines()
            .map(|line| line.split_once(" — ").unwrap().0)
            .collect();
        assert_eq!(
            names,
            expected
                .iter()
                .map(|(name, _, _)| *name)
                .collect::<Vec<_>>()
        );
        for (topic, guidance, command) in expected {
            let cli = Cli::try_parse_from(["yard", "guide", topic]).unwrap();
            let result = super::super::run_in(&cli, &|_| None).unwrap();
            assert!(
                result.text.contains(guidance),
                "{topic}: missing {guidance}"
            );
            let forms = result.text.split_once("## Command forms").unwrap().1;
            assert!(forms.contains(command), "{topic}: missing {command}");
            assert!(!result.text.contains("{{cards}}"));
        }
        let merge = show(Some("merge")).unwrap().text;
        assert!(merge.contains("every later first-parent commit"));
        assert!(merge.contains("merge of main onto the one before"));
        assert!(merge.contains("byte-identical"));
        assert!(merge.contains("Any other change needs a new approval"));
        assert!(
            show(Some("missing"))
                .unwrap_err()
                .to_string()
                .contains("yard guide")
        );
        let question = show(Some("question")).unwrap().text;
        assert!(question.contains("keep_list") && question.contains("yard card check"));
        assert!(question.contains("yard post"));
        assert!(
            show(Some("lesson"))
                .unwrap()
                .text
                .contains("yard lesson add")
        );
        assert!(show(Some("query")).unwrap().text.contains("tickets(id"));
    }

    #[test]
    fn actual_invalid_posts_name_the_guide() {
        use crate::config::{Config, testing};
        use crate::ports::clock::fake::FakeClock;
        use crate::store::Store;
        use crate::testing::TempDir;
        use crate::types::Timestamp;
        use std::sync::Arc;

        let dir = TempDir::new("guide", "posts");
        let path = dir.join("yard.toml");
        std::fs::write(&path, testing::full("yard.db")).unwrap();
        let config = Config::load(&path).unwrap();
        let store = Store::open(&config.database, Arc::new(FakeClock::new(Timestamp(1000))))
            .unwrap()
            .with_routing(config.park_routing());
        for kind in ["question", "decision"] {
            let cli = Cli::try_parse_from([
                "yard", "post", "--from", "surveyor", "--to", "owner", "--kind", kind, "--text",
                "body", "--quote", "1",
            ])
            .unwrap();
            let error =
                super::super::execute_store(&cli.command, &store, &config, &mut "".as_bytes())
                    .unwrap_err();
            assert!(
                error.to_string().contains("--quote needs --reply-to"),
                "{error}"
            );
            assert!(
                error.to_string().contains(&format!("yard guide {kind}")),
                "{error}"
            );

            // The backup guard refuses before a service or store is opened. This
            // exercises the client wrapper independently of the store wrapper.
            let client = Cli::try_parse_from([
                "yard", "--backup", "unused", "post", "--from", "surveyor", "--to", "owner",
                "--kind", kind, "--text", "body",
            ])
            .unwrap();
            let error = super::super::run_in(&client, &|_| None).unwrap_err();
            assert!(error.to_string().contains("--backup runs only"), "{error}");
            assert!(
                error.to_string().contains(&format!("yard guide {kind}")),
                "{error}"
            );
        }
    }

    #[test]
    fn refused_posts_point_to_their_guide() {
        for (kind, topic) in [
            (PostKind::Question, "question"),
            (PostKind::Decision, "decision"),
        ] {
            let error = post_result(kind, Err(CliError::Usage("refused".into()))).unwrap_err();
            assert!(error.to_string().contains(&format!("yard guide {topic}")));
            let error = post_result(
                kind,
                Err(CliError::Store(StoreError::Board("refused".into()))),
            )
            .unwrap_err();
            assert!(error.to_string().contains(&format!("yard guide {topic}")));
        }
    }
}
