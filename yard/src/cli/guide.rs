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
    ("decision", "Decisions, reach and ratification"),
    ("query", "Querying the store and its tables"),
    ("lesson", "Lessons and what not to record as one"),
    ("channel", "Channels and their threads"),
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
        "question" => (format!("## Questions to the owner\n{}\n\n## Cards\n{}\n\n## Worked cards\n{}", section("## Questions to the owner", "## Cards")?, section("## Cards", "## What is not a lesson")?.replace("{{cards}}", "the examples below"), CARDS), &[&["post"], &["card", "check"], &["decision", "record"]]),
        "decision" => (format!("## Deciding as a team\n{}\n\nThe authority file overrides older guidance and charters. See yard/docs/design/roles.md for the current rules.", section("## Deciding as a team", "## Questions to the owner")?), &[&["post"], &["decision", "record"], &["answer"], &["settle"]]),
        "query" => (format!("## Looking things up\n{}\n\nUse `yard query --schema` for the current tables and columns.", section("## Looking things up", "## End")?), &[&["query"]]),
        "lesson" => (format!("## Lessons\n{}\nA lesson is a fact about what a role should do differently, supported by evidence. Changes are proposed and take effect through the stand-up.", section("## What is not a lesson", "## Looking things up")?), &[&["lesson", "add"], &["lesson", "list"], &["lesson", "rescope"], &["lesson", "retire"]]),
        "channel" => ("Use the channel whose subject fits; otherwise open a channel, not General. A reply stays in its thread. A keeper maintains a channel's keyed threads. See yard/docs/design/console-api.md for the channel rules.".into(), &[&["work", "open"], &["work", "list"], &["work", "edit"], &["topic"]]),
        "merge" => ("A merge hold waits for its named event and clears itself. A second-review approval applies to the pushed head; a new head needs a new approval. See yard/docs/design/pipeline.md and yard/docs/design/repo-policy.md.".into(), &[&["ticket", "hold"], &["approve"], &["unpark"]]),
        "flake" => ("A flake claim is not a record on its own: CI must pass on the rerun. List recorded flaky tests with `yard flake list`; investigate recurring failures rather than weakening checks. See yard/docs/design/review-rounds.md.".into(), &[&["flake", "list"], &["search"]]),
        "release" => ("The release design and its gates are in yard/docs/design/release.md; it marks unbuilt work and open decisions. Yard's own install deploys passing main independently of published releases. Check deployment status before acting.".into(), &[&["deploy", "status"], &["deploy", "pick"]]),
        _ => return Err(CliError::Usage(format!("unknown guide {topic:?}; run `yard guide` to list topics"))),
    };
    let examples = match topic {
        "question" => {
            "`yard post --from <role> --to owner --kind question --text '<JSON>' [--card <file>]`\n`yard card check <file>`"
        }
        "decision" => {
            "`yard post --from <role> --to <role> --kind decision --ticket <id> --text <text> [--major]`\n`yard post --from <role> --to <role> --kind decision --reach repo --repo <owner/name> --doc <path> --text <text>`"
        }
        "query" => "`yard query \"SELECT id, title FROM tickets\"`\n`yard query --schema`",
        "lesson" => {
            "`yard lesson add --role <role> --kind <command|quirk|fact> --scope <scope> --evidence <id> --text <text>`\n`yard lesson list --role <role> [--subject <subject>]`"
        }
        "channel" => {
            "`yard work open --name <name> --slug <slug> --scope <scope> [--keeper <role>]`\n`yard topic place <post> --work <slug> [--by <role>]`"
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
        assert_eq!(list.text.lines().count(), TOPICS.len());
        for (topic, _) in TOPICS {
            let cli = Cli::try_parse_from(["yard", "guide", topic]).unwrap();
            let result = super::super::run_in(&cli, &|_| None).unwrap();
            assert!(result.text.contains("## Command forms"), "{topic}");
            assert!(!result.text.contains("{{cards}}"));
        }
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
        for (kind, body) in [("question", "not json"), ("decision", "")] {
            let cli = Cli::try_parse_from([
                "yard", "post", "--from", "surveyor", "--to", "owner", "--kind", kind, "--text",
                body,
            ])
            .unwrap();
            let result =
                super::super::execute_store(&cli.command, &store, &config, &mut "".as_bytes());
            let post_kind = if kind == "question" {
                PostKind::Question
            } else {
                PostKind::Decision
            };
            let error = post_result(post_kind, result).unwrap_err();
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
