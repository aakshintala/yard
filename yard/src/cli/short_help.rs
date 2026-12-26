//! Compact help for the yard CLI, derived from clap's command metadata.
//!
//! Holds: Help rendering and its parser wrapper; ordinary parsing stays in clap.

use std::ffi::OsString;
use std::fmt::Write;

use clap::{CommandFactory, Parser, error::ErrorKind};

use super::Cli;

pub(super) fn parse(args: Vec<OsString>) -> Result<Cli, clap::Error> {
    let result = <Cli as Parser>::try_parse_from(args.clone());
    let Err(error) = result else { return result };
    if error.kind() != ErrorKind::DisplayHelp {
        return Err(error);
    }

    // Root options can precede the built-in help subcommand.
    let mut i = 1;
    while let Some(arg) = args.get(i).and_then(|s| s.to_str()) {
        match arg {
            "--config" | "--backup" => i += 2,
            "--json" | "--direct" => i += 1,
            _ if arg.starts_with("--config=") || arg.starts_with("--backup=") => i += 1,
            _ => break,
        }
    }
    if args.get(i).is_some_and(|arg| arg == "help") {
        let mut long = args;
        long.remove(i);
        long.push("--help".into());
        return <Cli as Parser>::try_parse_from(long);
    }
    if !args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Err(error);
    }

    // Clap has already selected the command and validated the prefix. Its usage
    // line identifies the path even when options or their values precede it.
    let original = error.to_string();
    let Some(usage) = original.lines().find(|line| line.starts_with("Usage: ")) else {
        return Err(error);
    };
    let mut root = <Cli as CommandFactory>::command();
    root.build();
    let mut command = &root;
    let mut path = Vec::new();
    for word in usage
        .trim_start_matches("Usage: ")
        .split_whitespace()
        .skip(1)
    {
        if let Some(child) = command.find_subcommand(word) {
            path.push(word.to_owned());
            command = child;
        } else {
            break;
        }
    }
    // Let clap create a DisplayHelp error with its native, unprefixed help
    // formatting and stdout/exit status, rather than formatting a raw error.
    let mut text = clap::builder::StyledStr::new();
    text.push_str(&render(command, &path, usage));
    match clap::Command::new("yard")
        .override_help(text)
        .try_get_matches_from(["yard", "--help"])
    {
        Err(help) => Err(help),
        Ok(_) => unreachable!("clap's help flag always returns DisplayHelp"),
    }
}

/// The first sentence, on one line, capped at 100 characters at a word boundary.
fn summary(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = text
        .char_indices()
        .find_map(|(i, c)| {
            (c == '.' && text[i + 1..].chars().next().is_none_or(char::is_whitespace))
                .then_some(i + 1)
        })
        .unwrap_or(text.len());
    let sentence = &text[..end];
    if sentence.chars().count() <= 100 {
        return sentence.to_owned();
    }
    let prefix: String = sentence.chars().take(97).collect();
    let cut = prefix.rfind(' ').unwrap_or(prefix.len());
    format!("{}...", &prefix[..cut])
}

fn is_root_global(arg: &clap::Arg) -> bool {
    let id = arg.get_id().as_str();
    match id {
        "config" => arg.get_long() == Some("config"),
        "json" | "direct" | "backup" => arg.is_global_set() && arg.get_long() == Some(id),
        _ => false,
    }
}

fn render(command: &clap::Command, path: &[String], usage: &str) -> String {
    let mut out = String::new();
    if let Some(about) = command.get_about() {
        let _ = writeln!(out, "{}\n", summary(&about.to_string()));
    }
    let _ = writeln!(out, "{usage}");
    for child in command.get_subcommands().filter(|c| !c.is_hide_set()) {
        let description = child
            .get_about()
            .map(|s| summary(&s.to_string()))
            .unwrap_or_default();
        let _ = writeln!(out, "  {}  {}", child.get_name(), description);
    }
    let mut globals = Vec::new();
    for arg in command.get_arguments().filter(|a| !a.is_hide_set()) {
        if is_root_global(arg) {
            globals.push(format!("--{}", arg.get_id()));
            continue;
        }
        let mut name = String::new();
        if let Some(short) = arg.get_short() {
            let _ = write!(name, "-{short}");
        }
        if let Some(long) = arg.get_long() {
            if !name.is_empty() {
                name.push_str(", ");
            }
            let _ = write!(name, "--{long}");
        }
        if name.is_empty() {
            let values = arg
                .get_value_names()
                .map(|v| v.iter().map(ToString::to_string).collect::<Vec<_>>())
                .unwrap_or_else(|| vec![arg.get_id().to_string()]);
            for value in values {
                if !name.is_empty() {
                    name.push(' ');
                }
                let _ = write!(name, "<{value}>");
            }
        } else if arg.get_action().takes_values() {
            let values = arg
                .get_value_names()
                .map(|v| v.iter().map(ToString::to_string).collect::<Vec<_>>())
                .unwrap_or_else(|| vec![arg.get_id().to_string().to_uppercase()]);
            for value in values {
                let _ = write!(name, " <{value}>");
            }
        }
        let values: Vec<_> = arg
            .get_possible_values()
            .into_iter()
            .filter(|v| !v.is_hide_set())
            .map(|v| v.get_name().to_owned())
            .collect();
        if !values.is_empty() && !arg.is_hide_possible_values_set() {
            let _ = write!(name, " [possible: {}]", values.join(", "));
        }
        if !arg.is_hide_default_value_set() && !arg.get_default_values().is_empty() {
            let defaults = arg
                .get_default_values()
                .iter()
                .map(|v| v.to_string_lossy())
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(name, " [default: {defaults}]");
        }
        if let Some(help) = arg.get_help() {
            let _ = write!(name, "  {}", summary(&help.to_string()));
        }
        let _ = writeln!(out, "  {name}");
    }
    if !globals.is_empty() {
        let _ = writeln!(out, "  Global flags: {}", globals.join(", "));
    }
    let suffix = if path.is_empty() {
        String::new()
    } else {
        format!(" {}", path.join(" "))
    };
    let _ = writeln!(out, "Full text: yard help{suffix}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn help(args: &[&str]) -> String {
        Cli::try_parse_from(args).unwrap_err().to_string()
    }

    #[test]
    fn compact_help_and_full_help() {
        for name in ["post", "read"] {
            let short = help(&["yard", name, "--help"]);
            assert_eq!(short, help(&["yard", name, "-h"]));
            assert!(short.len() < 2500, "{}: {}", name, short.len());
            assert!(!short.starts_with("error:"), "{short}");
        }
        let root = Cli::try_parse_from(["yard", "--help"]).unwrap_err();
        assert_eq!(root.kind(), ErrorKind::DisplayHelp);
        assert!(!root.use_stderr());
        assert!(root.to_string().starts_with("Tickets and the conductor"));
        let post = help(&["yard", "post", "--help"]);
        assert!(post.starts_with("Write a post to a name, or to `all`."));
        let full = help(&["yard", "help", "read"]);
        let original = <Cli as Parser>::try_parse_from(["yard", "read", "--help"])
            .unwrap_err()
            .to_string();
        assert_eq!(full, original);
    }

    #[test]
    fn shelf_direct_has_its_value_and_description() {
        for command in ["ls", "put"] {
            let output = help(&["yard", "shelf", command, "--help"]);
            assert!(
                output.lines().any(|line| line.trim()
                    == "--direct <ROLE>  A role's Direct shelf, by the role's name"),
                "{output}"
            );
        }
    }

    #[test]
    fn every_command_has_visible_arguments_and_footer() {
        fn check(command: &clap::Command, path: &mut Vec<String>) {
            let mut args = vec!["yard".to_owned()];
            args.extend(path.iter().cloned());
            args.push("--help".to_owned());
            let output = Cli::try_parse_from(args).unwrap_err().to_string();
            let suffix = if path.is_empty() {
                String::new()
            } else {
                format!(" {}", path.join(" "))
            };
            assert_eq!(
                output.lines().last(),
                Some(format!("Full text: yard help{suffix}").as_str())
            );
            for arg in command.get_arguments().filter(|a| !a.is_hide_set()) {
                let name = arg
                    .get_long()
                    .map(|s| format!("--{s}"))
                    .or_else(|| arg.get_short().map(|s| format!("-{s}")))
                    .unwrap_or_else(|| {
                        let value = arg
                            .get_value_names()
                            .and_then(|v| v.first())
                            .map(|v| v.as_str())
                            .unwrap_or_else(|| arg.get_id().as_str());
                        format!("<{value}>")
                    });
                if is_root_global(arg) {
                    assert!(
                        output
                            .lines()
                            .any(|line| line.starts_with("  Global flags:")
                                && line
                                    .split_whitespace()
                                    .any(|word| word.trim_end_matches(',') == name)),
                        "global {name} missing in {path:?}"
                    );
                    continue;
                }
                let line = output
                    .lines()
                    .find(|line| {
                        line.starts_with("  ")
                            && line
                                .trim_start()
                                .split("  ")
                                .next()
                                .unwrap_or_default()
                                .split_whitespace()
                                .any(|word| word.trim_end_matches(',') == name)
                    })
                    .unwrap_or_else(|| panic!("missing line for {name} in {path:?}: {output}"));
                if arg.get_action().takes_values()
                    || arg.get_long().is_none() && arg.get_short().is_none()
                {
                    let values = arg
                        .get_value_names()
                        .map(|values| values.iter().map(ToString::to_string).collect::<Vec<_>>())
                        .unwrap_or_else(|| {
                            let id = arg.get_id().to_string();
                            vec![if arg.get_long().is_some() || arg.get_short().is_some() {
                                id.to_uppercase()
                            } else {
                                id
                            }]
                        });
                    for value in values {
                        assert!(
                            line.split_whitespace()
                                .any(|word| word == format!("<{value}>")),
                            "value {value} missing for {name} in {path:?}: {line}"
                        );
                    }
                }
                if let Some(text) = arg.get_help() {
                    let description = summary(&text.to_string());
                    assert!(description.chars().count() <= 100);
                    assert!(
                        line.ends_with(&description),
                        "description missing for {name} in {path:?}: {line}"
                    );
                }
            }
            for child in command
                .get_subcommands()
                .filter(|c| !c.is_hide_set() && c.get_name() != "help")
            {
                path.push(child.get_name().to_owned());
                check(child, path);
                path.pop();
            }
        }
        let mut root = Cli::command();
        root.build();
        check(&root, &mut Vec::new());
    }
}
