//! A run page's commands (console-api.md, Sessions, "Command"): what a tool call did, read from the
//! input its harness gave it, as one row that folds, and under it once open what went in and then
//! what came out. Input is read only when its shape is known; any other is shown as it was stored.

use rune::text::measure;
use rune::{El, Span, TextStyle, Tx, col, rich, text};
use rune_kit::Kit;
use serde_json::{Map, Value};

use super::{Session, number, totals::grouped};
use crate::client::sessions::Event;
use crate::ui::{Fit, State, text_size};

/// The most characters a row says of a command, a path or an input: more than one line holds on
/// any screen, so what a wrapped row draws stays short.
const ROW_CHARS: usize = 120;

/// What a tool call was given.
#[derive(Debug, PartialEq)]
struct Call {
    /// "Ran", "Read", "Edited", "Wrote", or the tool's name.
    did: String,
    /// The command, the path, or the input as it was stored; whole.
    what: String,
    /// Every field of the input that nothing else here holds, one to a line; empty when none.
    rest: String,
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
    let known = serde_json::from_str::<Map<String, Value>>(input)
        .ok()
        .and_then(|args| known(name, args));
    known.unwrap_or_else(|| Call {
        did: name.to_owned(),
        what: input.to_owned(),
        rest: String::new(),
        parts: Vec::new(),
    })
}

fn known(name: &str, mut args: Map<String, Value>) -> Option<Call> {
    const PATH: &[&str] = &["file_path", "path"];
    const WRITTEN: &[&str] = &["content", "streamContent"];
    let (did, what, parts) = match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" => ("Ran", take(&mut args, &["command"])?, Vec::new()),
        "read" => ("Read", take(&mut args, PATH)?, Vec::new()),
        "edit" => {
            let both = ["old_string", "new_string"]
                .iter()
                .all(|key| args.get(*key).is_some_and(Value::is_string));
            let parts = if both {
                vec![
                    Part::Old(take(&mut args, &["old_string"])?),
                    Part::New(take(&mut args, &["new_string"])?),
                ]
            } else {
                vec![Part::Text(take(&mut args, WRITTEN)?)]
            };
            ("Edited", take(&mut args, PATH)?, parts)
        }
        "write" => (
            "Wrote",
            take(&mut args, PATH)?,
            vec![Part::Text(take(&mut args, WRITTEN)?)],
        ),
        _ => return None,
    };
    let rest = args.iter().map(|(key, value)| match value {
        Value::String(words) => format!("{key}: {words}"),
        other => format!("{key}: {other}"),
    });
    let rest = rest.collect::<Vec<_>>().join("\n");
    (!what.trim().is_empty()).then(|| Call {
        did: did.to_owned(),
        what,
        rest,
        parts,
    })
}

/// Takes the first of `keys` that holds a string out of `args`, so what is left is what no part of
/// the call shows.
fn take(args: &mut Map<String, Value>, keys: &[&str]) -> Option<String> {
    let key = keys
        .iter()
        .find(|key| args.get(**key).is_some_and(Value::is_string))?;
    match args.remove(*key) {
        Some(Value::String(words)) => Some(words),
        _ => None,
    }
}

/// What a row says of `what`: its first line that isn't blank, cut at [`ROW_CHARS`].
fn first(what: &str) -> String {
    let line = what
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    match line.char_indices().nth(ROW_CHARS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// The words of a row as it draws them, for its name.
pub(super) struct Drawn {
    /// The width and the text size they were cut for.
    width: f32,
    size: f32,
    words: String,
}

/// The span of `shown`, a row's words, past its first `did` bytes: the command, in `mono`.
fn command_span(shown: &str, did: usize, mono: &Span) -> Vec<Span> {
    let span = Span {
        start: did as u32,
        end: shown.len() as u32,
        ..mono.clone()
    };
    if did < shown.len() {
        vec![span]
    } else {
        Vec::new()
    }
}

/// `shown` as Rune draws it on one line `width` points wide: whole when it fits, otherwise the most
/// characters that fit with "…" after them. `did` and `mono` are [`command_span`]'s; `slack` is how
/// far past its box Rune lets a line run before it cuts it.
fn cut(shown: &str, did: usize, font: TextStyle, mono: &Span, width: f32, slack: f32) -> String {
    let fits = |words: &str| {
        measure(words, &command_span(words, did, mono), font, None).0 <= width + slack
    };
    if fits(shown) {
        return shown.to_owned();
    }
    let ends: Vec<usize> = rune_unicode::graphemes(shown)
        .scan(0, |at, g| {
            *at += g.len();
            Some(*at)
        })
        .collect();
    let words = |n: usize| format!("{}…", shown[..ends[n - 1]].trim_end());
    // The first character stays however narrow the row is.
    let (mut least, mut most) = (1, ends.len().saturating_sub(1).max(1));
    while least < most {
        let mid = (least + most).div_ceil(2);
        if fits(&words(mid)) {
            least = mid;
        } else {
            most = mid - 1;
        }
    }
    words(least)
}

/// `text` with `mark` before each of its lines.
fn marked(mark: char, text: &str) -> String {
    text.split('\n')
        .map(|l| format!("{mark} {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The row of tool event `e`, and what it opens to when it is `open`. A call with nothing to open
/// (a job reading its own ticket's run gets the tool's name alone) is a row and no button.
pub(super) fn view(s: &Session, e: &Event, open: bool, k: &Kit) -> El {
    let meta = &e.meta;
    let call = call(
        meta.get("name").and_then(Value::as_str).unwrap_or("Tool"),
        &e.text,
    );
    let output = meta.get("result").and_then(Value::as_str).unwrap_or("");
    let failed = meta.get("failed").and_then(Value::as_bool) == Some(true);
    let cut_off = number(meta, "left_out").filter(|n| *n > 0);

    let shown = format!("{} {}", call.did, first(&call.what))
        .trim_end()
        .to_owned();
    let empty = call.what.is_empty() && output.is_empty() && cut_off.is_none();
    let mut line = super::line(format!("command-{}", e.n), e, k);
    // One text, so a long tool name is cut with the words. At large text, what no longer fits beside
    // the time goes to lines of its own.
    let mono = Span {
        weight: Some(k.ty.mono.weight),
        size: Some(k.ty.mono.size),
        color: Some(k.c.text_muted),
        mono: true,
        ..Span::default()
    };
    let (did, font) = (call.did.len(), k.ty.ui_medium);
    let mut words = rich(shown.clone(), command_span(&shown, did, &mono))
        .key(format!("command-words-{}", e.n))
        .font(font)
        .color(k.c.text_base)
        .wrap_anywhere()
        .fit(k)
        .grow(1.0)
        .min_w(0.0)
        .flex_basis(k.text_size(120.0));
    if !empty {
        // The name is the words the row draws, which only its width tells. A wrapped row draws all.
        let wraps = text_size::larger_than_plain(k);
        let drawn = s
            .drawn
            .get(&e.n)
            .filter(|_| !wraps)
            .map_or(&shown, |d| &d.words);
        let label = if failed {
            format!("{drawn}, Failed")
        } else {
            drawn.clone()
        };
        line = super::folds(line, label, s, e, open);
        let (at, n) = (s.at, e.n);
        words = words.on_layout_tx(
            move |st: &mut State, [_, _, width, _]: [f32; 4], tx: &mut Tx| {
                // This runs as the row scrolls too; only a new width or size draws the page again.
                let Some(s) = super::find(st, at).filter(|_| !wraps) else {
                    return tx.live_only();
                };
                if s.drawn
                    .get(&n)
                    .is_some_and(|d| d.width == width && d.size == font.size)
                {
                    return tx.live_only();
                }
                let words = cut(&shown, did, font, &mono, width, 0.5 / tx.scale());
                s.drawn.insert(
                    n,
                    Drawn {
                        width,
                        size: font.size,
                        words,
                    },
                );
            },
        );
    }
    line = line.flex_wrap().child(words);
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
    if !call.rest.is_empty() {
        out = out.child(mono(call.rest).color(k.c.text_muted));
    }
    for part in call.parts {
        let side = |mark, words: &str, ink, fill| {
            mono(marked(mark, words))
                .color(ink)
                .w_full()
                .fill(fill)
                .radius(4.0)
                .px(8.0)
                .py(4.0)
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
    if let Some(n) = cut_off {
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
pub(super) mod tests;
