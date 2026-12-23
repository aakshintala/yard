//! A run page's commands (console-api.md, Sessions, "Command"): what a tool call did, read from the
//! input its harness gave it, as one row that folds, and under it once open what went in and then
//! what came out. Input is read only when its shape is known; any other is shown as it was stored.

use rune::{El, Span, col, rich, text};
use rune_kit::Kit;
use serde_json::{Map, Value};

use super::{Session, number, totals::grouped};
use crate::client::sessions::Event;
use crate::ui::Fit;

/// The most characters a row says of a command, a path or an input: more than one line holds on
/// any screen, so what a wrapped row draws, and what VoiceOver reads, stays short.
const ROW_CHARS: usize = 120;

/// What a tool call was given.
#[derive(Debug, PartialEq)]
struct Call {
    /// "Ran", "Read", "Edited", "Wrote", or the tool's name.
    did: String,
    /// The command, the path, or the input as it was stored; whole.
    what: String,
    /// What an edit or a write held beside its path, in order.
    parts: Vec<Part>,
}

#[derive(Debug, PartialEq)]
enum Part {
    Old(String),
    New(String),
    /// The new text of an edit or write that doesn't say what was there before.
    Text(String),
}

/// Reads `input`, the JSON tool `name` was called with. The harnesses name a shell `Bash`, `bash` or
/// `shell`, and a path `file_path` or `path`. Input that is cut short, isn't JSON, or lacks what its
/// tool needs keeps the tool's name and is given back as it is.
fn call(name: &str, input: &str) -> Call {
    let known = serde_json::from_str::<Map<String, Value>>(input).ok().and_then(|args| known(name, &args));
    known.unwrap_or_else(|| Call { did: name.to_owned(), what: input.to_owned(), parts: Vec::new() })
}

fn known(name: &str, args: &Map<String, Value>) -> Option<Call> {
    let any = |keys: &[&str]| keys.iter().find_map(|k| args.get(*k)?.as_str()).map(str::to_owned);
    let path = || any(&["file_path", "path"]);
    let written = || any(&["content", "streamContent"]).map(|t| vec![Part::Text(t)]);
    let (did, what, parts) = match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" => ("Ran", any(&["command"])?, Vec::new()),
        "read" => ("Read", path()?, Vec::new()),
        "edit" => {
            let lines = any(&["old_string"]).zip(any(&["new_string"]));
            let parts = lines.map(|(old, new)| vec![Part::Old(old), Part::New(new)]).or_else(written)?;
            ("Edited", path()?, parts)
        }
        "write" => ("Wrote", path()?, written()?),
        _ => return None,
    };
    (!what.trim().is_empty()).then(|| Call { did: did.to_owned(), what, parts })
}

/// What a row says of `what`: its first line that isn't blank, cut at [`ROW_CHARS`].
fn first(what: &str) -> String {
    let line = what.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    match line.char_indices().nth(ROW_CHARS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// `text` with `mark` before each of its lines.
fn marked(mark: char, text: &str) -> String {
    text.split('\n').map(|l| format!("{mark} {l}")).collect::<Vec<_>>().join("\n")
}

/// The row of tool event `e`, and what it opens to when it is `open`. A call with nothing to open
/// (a job reading its own ticket's run gets the tool's name alone) is a row and no button.
pub(super) fn view(s: &Session, e: &Event, open: bool, k: &Kit) -> El {
    let meta = &e.meta;
    let call = call(meta.get("name").and_then(Value::as_str).unwrap_or("Tool"), &e.text);
    let output = meta.get("result").and_then(Value::as_str).unwrap_or("");
    let failed = meta.get("failed").and_then(Value::as_bool) == Some(true);
    let cut = number(meta, "left_out").filter(|n| *n > 0);

    let words = first(&call.what);
    let shown = format!("{} {words}", call.did).trim_end().to_owned();
    let mut label = shown.clone();
    if failed {
        label += ", Failed";
    }
    let empty = call.what.is_empty() && output.is_empty() && cut.is_none();
    let mut line = super::line(format!("command-{}", e.n), e, k);
    if !empty {
        line = super::folds(line, label, s, e, open);
    }
    // One text, so a long tool name is cut with the words. At large text, what no longer fits beside
    // the time goes to lines of its own.
    let mono = Span { weight: Some(k.ty.mono.weight), size: Some(k.ty.mono.size), mono: true, ..Span::default() };
    let words = Span { start: call.did.len() as u32, end: shown.len() as u32, color: Some(k.c.text_muted), ..mono };
    line = line.flex_wrap().child(
        rich(shown, vec![words])
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .wrap_anywhere()
            .fit(k)
            .grow(1.0)
            .min_w(0.0)
            .flex_basis(k.text_size(120.0)),
    );
    if failed {
        line = line.child(text("Failed").font(k.ty.ui).color(k.c.danger.fg));
    }
    if !empty {
        line = line.child(super::arrow(open, k));
    }
    let mut out = col().w_full().gap(4.0).child(line);
    if !open || empty {
        return out;
    }

    let mono = |words: String| text(words).font(k.ty.mono).wrap_anywhere();
    if !call.what.is_empty() {
        out = out.child(mono(call.what).color(k.c.text_base));
    }
    for part in call.parts {
        let side = |mark, words: &str, ink, fill| {
            mono(marked(mark, words)).color(ink).w_full().fill(fill).radius(4.0).px(8.0).py(4.0)
        };
        out = match part {
            Part::Old(t) | Part::New(t) | Part::Text(t) if t.is_empty() => out,
            Part::Old(t) => out.child(side('−', &t, k.c.danger.fg, k.c.danger.bg)),
            Part::New(t) => out.child(side('+', &t, k.c.success.fg, k.c.success.bg)),
            Part::Text(t) => out.child(mono(t).color(k.c.text_base).pl(12.0)),
        };
    }
    if !output.is_empty() {
        out = out.child(mono(output.to_owned()).color(k.c.text_muted).pl(12.0));
    }
    if let Some(n) = cut {
        let words = match n {
            1 => "1 more byte was not kept".to_owned(),
            n => format!("{} more bytes were not kept", grouped(n)),
        };
        out = out.child(text(words).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    out
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
