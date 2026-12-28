//! One-line forms of the commands roles use most, for the activation preamble
//! and `yard guide commands`. Flag names and positionals are read from the
//! command definitions, and every argument they require is in the line.
//!
//! Edit it for: which commands are listed, their order, and the flags a form
//! shows beyond those the definition requires (ones only the handler asks for).

use super::Cli;

/// How many of [`FORMS`], from the first, the activation preamble always has.
/// The rest are added while its limit has room.
pub(crate) const ALWAYS: usize = 11;

/// A command's path and the arguments its form names, by clap id. `a|b` is one
/// of several, `[a]` optional, `a=x` shows `x` as the value.
type Form = (&'static str, &'static [&'static str]);

/// Most used first.
const FORMS: &[Form] = &[
    ("unpark", &["ticket", "why|ruling"]),
    // Two forms: only a new title or body takes `--at`, and must.
    (
        "ticket edit",
        &["ticket", "title|body_file=f", "at=revision"],
    ),
    ("ticket edit", &["ticket", "summary|work|labels|visible="]),
    ("ticket place", &["ticket", "node", "decision=id"]),
    ("answer", &["ticket", "text|text_file=f"]),
    (
        "ticket new",
        &["repo=owner/name", "title", "summary", "[body_file=f]"],
    ),
    (
        "commitment add",
        &["role=role", "when=trigger", "then", "[no_event=why]"],
    ),
    (
        "ticket hold",
        &["ticket", "until=trigger", "why", "[merge_only]"],
    ),
    ("note", &["ticket", "text"]),
    (
        "post",
        &[
            "from=role",
            "ask|fyi|to=name",
            "kind=kind",
            "text|text_file=f",
            "[reply_to=id]",
        ],
    ),
    ("ticket mark", &["args=ticket mark", "[clear]"]),
    ("activation end", &["settled|waiting_on=name", "why"]),
    ("read", &["topic=id", "[after=id]"]),
    ("resolve", &["id=post", "by=role"]),
    ("settle", &["ticket", "findings=finding", "ruling"]),
    ("approve", &["ticket", "head=sha"]),
    ("journal add", &["text"]),
];

/// Every form, in order, each as ``- `<command>` `` without the leading `yard`.
pub(crate) fn lines() -> Result<Vec<String>, String> {
    let mut root = Cli::command();
    root.build();
    FORMS.iter().map(|form| line(&root, form)).collect()
}

fn line(root: &clap::Command, (path, named): &Form) -> Result<String, String> {
    let mut command = root;
    for name in path.split(' ') {
        command = command
            .find_subcommand(name)
            .ok_or_else(|| format!("no command `yard {path}`"))?;
    }
    let mut shown = Vec::new();
    let mut words = vec![path.to_string()];
    for &token in *named {
        let optional = token.starts_with('[');
        let token = token.trim_start_matches('[').trim_end_matches(']');
        let mut choices = Vec::new();
        for choice in token.split('|') {
            let (id, value) = match choice.split_once('=') {
                Some((id, value)) => (id, Some(value)),
                None => (choice, None),
            };
            let arg = command
                .get_arguments()
                .find(|arg| arg.get_id().as_str() == id)
                .ok_or_else(|| format!("`yard {path}` has no argument {id}"))?;
            shown.push(id);
            choices.push(word(arg, value));
        }
        let joined = choices.join("|");
        words.push(match (optional, choices.len()) {
            (true, _) => format!("[{joined}]"),
            (false, 1) => joined,
            (false, _) => format!("({joined})"),
        });
    }
    for arg in command.get_arguments() {
        if arg.is_required_set() && !shown.contains(&arg.get_id().as_str()) {
            words.push(word(arg, None));
        }
    }
    let command = format!("- `{}`", words.join(" "));
    let guidance = match *path {
        "note" => ": text line 2: Read at <12 hex>. or Read at: none.",
        "commitment add" => ": one-time at: or in: --no-event <why> required",
        _ => "",
    };
    Ok(format!("{command}{guidance}"))
}

/// One argument as typed. `value` overrides the placeholder; empty leaves it out.
fn word(arg: &clap::Arg, value: Option<&str>) -> String {
    let id = arg.get_id().as_str();
    let Some(long) = arg.get_long() else {
        let value = value.unwrap_or(id);
        return value
            .split(' ')
            .map(|name| format!("<{name}>"))
            .collect::<Vec<_>>()
            .join(" ");
    };
    match value {
        Some("") => format!("--{long}"),
        _ if !arg.get_action().takes_values() => format!("--{long}"),
        value => format!("--{long} <{}>", value.unwrap_or("s")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Store::edit_ticket` refuses a new title or body with no `--at`,
    /// which the parser does not.
    #[test]
    fn a_form_that_changes_ticket_text_names_the_revision() {
        let lines = lines().unwrap();
        let text: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("--title <s>|") || line.contains("--body-file"))
            .filter(|line| line.starts_with("- `ticket edit "))
            .collect();
        assert_eq!(text.len(), 1, "{lines:?}");
        assert!(text[0].contains("--at <revision>"), "{}", text[0]);
        assert!(!text[0].contains("[--at"), "{}", text[0]);
    }

    #[test]
    fn forms_explain_note_and_timed_reminder_requirements() {
        let lines = lines().unwrap();
        let note = lines
            .iter()
            .find(|line| line.starts_with("- `note "))
            .unwrap();
        assert!(
            note.contains("Read at <12 hex>.") && note.contains("Read at: none."),
            "{note}"
        );
        let commitment = lines
            .iter()
            .find(|line| line.starts_with("- `commitment add "))
            .unwrap();
        assert!(
            commitment.contains("at:")
                && commitment.contains("in:")
                && commitment.contains("--no-event")
                && commitment.contains("required"),
            "{commitment}"
        );
    }

    #[test]
    fn every_form_is_short_has_the_required_flags_and_parses() {
        let lines = lines().unwrap();
        assert_eq!(lines.len(), FORMS.len());
        for line in lines {
            assert!(line.len() <= 150, "{line}");
            // The first of each choice, every optional left out.
            let mut text = line
                .trim_start_matches("- `")
                .split('`')
                .next()
                .unwrap()
                .to_string();
            while let Some(start) = text.find('[') {
                let end = start + text[start..].find(']').unwrap();
                text.replace_range(start..=end, "");
            }
            while let Some(start) = text.find('(') {
                let end = start + text[start..].find(')').unwrap();
                let first = text[start + 1..end].split('|').next().unwrap().to_string();
                text.replace_range(start..=end, &first);
            }
            let mut args = vec!["yard".to_string()];
            for word in text.split_whitespace() {
                args.push(match word {
                    "<ticket>" => "t-1".to_string(),
                    "<id>" | "<post>" | "<finding>" | "<revision>" => "1".to_string(),
                    "<kind>" => "post".to_string(),
                    word if word.starts_with('<') => "x".to_string(),
                    word => word.to_string(),
                });
            }
            if let Err(error) = Cli::try_parse_from(&args) {
                panic!("{line}: {error}");
            }
        }
    }
}
