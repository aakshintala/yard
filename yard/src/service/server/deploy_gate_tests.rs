//! Every CLI command is classified, and refused writes leave no bytes behind.

use super::*;
use std::collections::BTreeSet;

/// Literal read/deploy exceptions from worker.md 9a. Paths come from clap,
/// independently of the server's enum match, including hidden commands.
const ACCEPTED: &[&str] = &[
    "page check",
    "page fill",
    "page list",
    "guide",
    "repo look",
    "ticket show",
    "ticket template",
    "ticket list",
    "ticket ready",
    "events",
    "milestone list",
    "read",
    "work list",
    "topic list",
    "file get",
    "file read",
    "wait",
    "settings",
    "status",
    "token list",
    "owner list",
    "commitment list",
    "lesson list",
    "session list",
    "session show",
    "session search",
    "journal list",
    "journal show",
    "entry show",
    "entry list",
    "entry history",
    "shelf ls",
    "state check",
    "search",
    "query",
    "activation brief",
    "activation list",
    "activation show",
    "activation cost",
    "activation compact-note",
    "activation restore",
    "improve inputs",
    "ledger list",
    "job list",
    "job log",
    "job show",
    "job output",
    "deploy status",
    "deploy stop",
    "deploy pick",
    "config check",
    "archive search",
    "archive show",
    "credential",
    "waits",
    "pipeline show",
    "pipeline check",
    "card check",
    "flake list",
    "stats pipeline",
    "stats speed",
    "role list",
    "role show",
    "role mark",
    "role mark list",
    "find uses",
    "find may",
    "skill list",
    "skill show",
    "skill read",
];

/// A value accepted by this argument's own parser; no command is executed
/// to invent its input. Named overrides below cover cross-argument rules.
fn value(arg: &clap::Arg) -> String {
    if let Some(mut values) = arg.get_value_parser().possible_values()
        && let Some(value) = values.next()
    {
        return value.get_name().to_string();
    }
    for value in [
        "1", "x", "post", "task", "quick", "normal", "yes", "no", "1d", "t-1", "fact", "command",
        "quirk",
    ] {
        // hermetic: clap builds an in-memory argument parser, not a child process.
        let probe = clap::Command::new("probe")
            .arg(clap::Arg::new("value").value_parser(arg.get_value_parser().clone()));
        if probe.try_get_matches_from(["probe", value]).is_ok() {
            return value.to_string();
        }
    }
    panic!("no example value for {}", arg.get_id());
}

fn examples(
    command: &clap::Command,
    path: Vec<String>,
    out: &mut Vec<(String, Command)>,
    errors: &mut Vec<String>,
) {
    let children: Vec<_> = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .collect();
    if !children.is_empty() {
        for child in children {
            let mut path = path.clone();
            path.push(child.get_name().to_string());
            examples(child, path, out, errors);
        }
        return;
    }
    let name = path.join(" ");
    let mut args = vec!["yard".to_string(), "--config".into(), "c".into()];
    args.extend(path);
    for arg in command.get_arguments().filter(|arg| arg.is_required_set()) {
        if let Some(long) = arg.get_long() {
            args.push(format!("--{long}"));
        }
        if arg.get_action().takes_values() {
            if arg.is_last_set() {
                args.push("--".into());
            }
            let count = arg
                .get_num_args()
                .map_or(1, |range| range.min_values().max(1));
            args.extend((0..count).map(|_| value(arg)));
        }
    }
    let extra: &[&str] = match name.as_str() {
        "read" => &["--id", "1"],
        "query" => &["--schema"],
        "entry set" => &["--text", "text"],
        "shelf put" => &[
            "work",
            "--url",
            "https://example.invalid/",
            "--title",
            "title",
        ],
        "ticket milestone" => &["1"],
        "outside ask" => &["--title", "title"],
        "ticket edit" => &["--title", "title"],
        "answer" | "post" | "edit" => &["--text", "text"],
        "decision record" => &["--ticket", "1"],
        "topic place" => &["--work", "work"],
        "topic attach" | "token revoke" => &["1"],
        "role picture" | "role name" => &["--clear"],
        "set" => &["value", "--why", "reason"],
        "commitment mark" => &["--normal-model"],
        "shelf ls" => &["work"],
        "state rebuild" => &["--all"],
        "find" => &["question"],
        "activation end" => &["--settled"],
        _ => &[],
    };
    args.extend(extra.iter().map(|s| s.to_string()));
    match crate::cli::Cli::try_parse_from(&args) {
        Ok(parsed) => out.push((name, parsed.command)),
        Err(error) => errors.push(format!("{name}: {args:?}: {error}")),
    }
}

fn bytes(world: &deploy_tests::World) -> Vec<Option<Vec<u8>>> {
    let database = &world.server.config.get().database;
    [
        database.clone(),
        std::path::PathBuf::from(format!("{}-wal", database.display())),
    ]
    .iter()
    .map(|path| match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{error}"),
    })
    .collect()
}

#[test]
fn every_command_is_explicitly_accepted_or_refused_without_changing_the_store() {
    let world = deploy_tests::world("every-command");
    let mut root = crate::cli::Cli::command();
    root.build();
    let mut commands = Vec::new();
    let mut errors = Vec::new();
    examples(&root, Vec::new(), &mut commands, &mut errors);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    // Export also reads a thread without a subcommand. Status has both a
    // read and two write forms; these are distinct choices at the gate.
    for (name, words) in [
        ("export", "export --topic 1"),
        ("status role", "status --role surveyor --doing work"),
        ("status note", "status --note example/widgets"),
        ("role mark list", "role mark --list"),
        (
            "role mark glyph",
            "role mark --role surveyor --glyph circle",
        ),
        (
            "role mark colour",
            "role mark --role surveyor --colour blue",
        ),
        ("find uses", "find --uses"),
    ] {
        commands.push((
            name.into(),
            crate::cli::Cli::try_parse_from(
                ["yard", "--config", "c"]
                    .into_iter()
                    .chain(words.split_whitespace()),
            )
            .unwrap()
            .command,
        ));
    }
    for (name, record) in [
        ("find may", serde_json::Value::Null),
        (
            "find record",
            serde_json::json!({
                "session": null, "activation": null, "ticket": null, "repo": null,
                "question": "question", "answer": "answer", "cost_micro_usd": null, "ms": 1, "sources": []
            }),
        ),
    ] {
        // Internal finder requests arrive serialized, not as CLI flags.
        commands.push((
            name.into(),
            serde_json::from_value(serde_json::json!({"find": {
                "question": null, "ticket": null, "repo": null, "uses": false,
                "may": true, "record": record
            }}))
            .unwrap(),
        ));
    }
    let mut accepted: BTreeSet<_> = ACCEPTED.iter().copied().collect();
    accepted.insert("export");
    let mut seen = BTreeSet::new();
    let before = bytes(&world);
    let records = crate::store::testing::dump(&world.store);
    for (name, command) in commands {
        let is_accepted = accepted.contains(name.as_str());
        assert_eq!(!needs_confirmed(&command), is_accepted, "{name}");
        seen.insert(name.clone());
        if is_accepted {
            continue;
        }
        let request = Request {
            command,
            stdin: "text".into(),
            token: None,
        };
        let response = world
            .server
            .respond(&request, actor::own_uid(), &mut || false);
        let Response::Error(error) = response else {
            panic!("{name} ran")
        };
        assert_eq!(error.code, Some(FailureCode::Deploying), "{name}: {error}");
        assert!(bytes(&world) == before, "{name} changed database bytes");
        assert_eq!(
            crate::store::testing::dump(&world.store),
            records,
            "{name} changed records"
        );
    }
    for path in accepted {
        assert!(seen.contains(path), "accepted path not exercised: {path}");
    }
}
