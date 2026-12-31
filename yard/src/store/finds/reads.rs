//! Whether one tool call of a session log opens a source of a find.
//!
//! Holds: The tools and shell commands that count as reading a file, ticket,
//! post or decision.
//!
//! Edit it for: A harness's read tool, or a command that reads, that is not
//! counted.

use serde_json::Value;

use crate::values::ids::TicketId;

/// The programs that open a file they are given.
const READERS: [&str; 11] = [
    "cat", "sed", "head", "tail", "nl", "awk", "less", "more", "bat", "grep", "rg",
];

/// Whether the call of `tool` with `input` reads what `reference` names.
pub(super) fn reads(tool: &str, input: &str, reference: &str) -> bool {
    let value: Value = serde_json::from_str(input).unwrap_or_default();
    let command = match &value["command"] {
        Value::String(command) => Some(commands(command)),
        Value::Array(argv) => Some(vec![
            argv.iter()
                .filter_map(|word| word.as_str().map(str::to_string))
                .collect(),
        ]),
        _ => None,
    };
    if let Some(commands) = command {
        return commands.iter().any(|words| runs(words, reference));
    }
    if is_record(reference) {
        return false;
    }
    let tool = tool.to_ascii_lowercase();
    let opens = ["read", "view", "grep"]
        .iter()
        .any(|name| tool.contains(name));
    opens
        && ["file_path", "path"]
            .iter()
            .filter_map(|key| value[*key].as_str())
            .any(|path| names(path, file_of(reference)))
}

/// A ticket, post or decision, which only `yard` opens.
fn is_record(reference: &str) -> bool {
    reference.parse::<TicketId>().is_ok()
        || reference.starts_with("post:")
        || reference.starts_with("decision:")
}

fn file_of(reference: &str) -> &str {
    reference
        .rsplit_once(':')
        .map_or(reference, |(path, _)| path)
}

/// Whether the argument `word` names the repository file `path`: itself, at
/// the end of a longer path, or after a revision (`main:<path>`).
fn names(word: &str, path: &str) -> bool {
    !path.is_empty()
        && word
            .strip_suffix(path)
            .is_some_and(|before| before.is_empty() || before.ends_with(['/', ':']))
}

/// The simple commands of a shell line, each as its words, quotes removed.
fn commands(line: &str) -> Vec<Vec<String>> {
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => word.get_or_insert_default().extend(chars.next()),
            (None, c) if c.is_whitespace() || "|&;()<>".contains(c) => {
                if let (Some(word), Some(words)) = (word.take(), commands.last_mut()) {
                    words.push(word);
                }
                // What a redirect writes to is not read.
                if c == '>' {
                    if let Some(words) = commands.last_mut() {
                        words.push(">".to_string());
                    }
                } else if c == '\n' || "|&;()".contains(c) {
                    commands.push(Vec::new());
                }
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    if let (Some(word), Some(words)) = (word, commands.last_mut()) {
        words.push(word);
    }
    commands
}

/// Whether the simple command `words` reads what `reference` names.
fn runs(words: &[String], reference: &str) -> bool {
    let mut words = words
        .iter()
        .map(String::as_str)
        .take_while(|word| *word != ">")
        .skip_while(|word| word.contains('='));
    let Some(program) = words.next() else {
        return false;
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let args: Vec<&str> = words.collect();
    // A harness may hand its command to a shell.
    if matches!(program, "sh" | "bash" | "zsh") {
        return args
            .iter()
            .position(|arg| arg.starts_with('-') && arg.ends_with('c'))
            .and_then(|at| args.get(at + 1))
            .is_some_and(|line| commands(line).iter().any(|words| runs(words, reference)));
    }
    if program == "yard" {
        return yard_reads(&args, reference);
    }
    if is_record(reference) {
        return false;
    }
    let args = match program {
        "git" if args.first() == Some(&"show") => &args[1..],
        program if READERS.contains(&program) => &args[..],
        _ => return false,
    };
    let path = file_of(reference);
    operands(program, args).iter().any(|word| names(word, path))
}

/// The arguments of a reader that may name a file: not its flags, and not the
/// pattern or script that `grep`, `rg`, `sed` and `awk` take first.
fn operands<'a>(program: &str, args: &[&'a str]) -> Vec<&'a str> {
    let searches = matches!(program, "grep" | "rg");
    let mut scripted = searches || matches!(program, "sed" | "awk");
    let mut files = Vec::new();
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        if scripted && matches!(arg, "-e" | "-f") {
            scripted = false;
            args.next();
        } else if searches && matches!(arg, "-A" | "-B" | "-C" | "-m" | "-g" | "-t") {
            args.next();
        } else if arg.starts_with('-') {
        } else if scripted {
            scripted = false;
        } else {
            files.push(arg);
        }
    }
    files
}

/// Whether `yard <args>` shows the ticket, post or decision `reference`.
fn yard_reads(args: &[&str], reference: &str) -> bool {
    let show = args.windows(2).position(|pair| pair == ["ticket", "show"]);
    let read = args.iter().position(|arg| *arg == "read");
    if let Ok(ticket) = reference.parse::<TicketId>() {
        let same = |word: &str| {
            let number = word.strip_prefix("t-").unwrap_or(word);
            number.parse() == Ok(ticket.0)
        };
        if let Some(at) = show {
            return args[at + 2..].iter().any(|arg| same(arg));
        }
        return read.is_some()
            && (args.contains(&reference)
                || args
                    .windows(2)
                    .any(|pair| pair[0] == "--ticket" && same(pair[1]))
                || args
                    .iter()
                    .any(|arg| arg.strip_prefix("--ticket=").is_some_and(same)));
    }
    let Some((kind, id)) = reference.split_once(':') else {
        return false;
    };
    matches!(kind, "post" | "decision")
        && read.is_some()
        && args.iter().enumerate().any(|(n, arg)| {
            let ticket = n > 0 && args[n - 1] == "--ticket";
            !ticket && (*arg == id || *arg == reference || *arg == format!("--id={id}"))
        })
}
