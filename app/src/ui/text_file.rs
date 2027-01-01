//! A Markdown, plain text, CSV or JSON file on a screen of its own (app.md, Files on a post in
//! the app): its name in the bar, then what it says, read from `GET /api/files/{id}/text`.
//! Markdown draws as a post does and JSON as a code block; CSV and plain text are in the
//! fixed-width font, unwrapped, scrolling both ways. A press on such a file in a post
//! (`image.rs`), on a shelf or in a thread's rail (`shelf.rs`) opens it, and Back returns there.

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::settings::note;
use super::{Device, Screen, State, links};
use crate::client::files::{self, File};
use crate::ui::Fit as _;

/// Markdown and JSON are at most this wide, centred in the window (Files on a post in the app).
const MOST: f32 = 960.0;

pub(crate) struct TextFile {
    origin: String,
    id: u64,
    name: String,
    kind: String,
    read: Read,
}

enum Read {
    Loading,
    /// The server's original text and what the body draws after linking or fencing it.
    Ready {
        original: String,
        shown: String,
    },
    Failed,
}

/// Opens `file` of `origin`, and reads it.
pub(super) fn open(st: &mut State, origin: String, file: &File) {
    super::places::cover(st);
    let id = file.id;
    super::push(
        st,
        Screen::TextFile(TextFile {
            origin: origin.clone(),
            id,
            name: file.name.clone(),
            kind: file.kind.clone(),
            read: Read::Loading,
        }),
    );
    fetch(st, origin, id);
}

/// Every open screen of file `id` of `origin`.
fn open_on<'a>(
    st: &'a mut State,
    origin: &'a str,
    id: u64,
) -> impl Iterator<Item = &'a mut TextFile> {
    st.screens.iter_mut().filter_map(move |(_, s)| match s {
        Screen::TextFile(f) if f.id == id && f.origin == origin => Some(f),
        _ => None,
    })
}

fn fetch(st: &mut State, origin: String, id: u64) {
    let from = origin.clone();
    super::run(
        st,
        move |f| files::text(f, &from, id),
        move |st, answer, _: &mut Tx| {
            let known = links::Known::of(super::home::nav_now(st), None, None);
            for f in open_on(st, &origin, id) {
                f.read = match &answer {
                    Ok(said) => Read::Ready {
                        original: said.clone(),
                        shown: shown(&f.kind, said, &known),
                    },
                    Err(_) => Read::Failed,
                };
            }
        },
    );
}

/// `said` as the body draws a file of `kind`.
fn shown(kind: &str, said: &str, known: &links::Known) -> String {
    match kind {
        "markdown" => links::link(said, known),
        "json" => fenced(said),
        _ => said.to_owned(),
    }
}

/// `json` as one code block: its fence is longer than any run of backticks in it.
fn fenced(json: &str) -> String {
    let longest = json.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let end = if json.ends_with('\n') { "" } else { "\n" };
    format!("{fence}json\n{json}{end}{fence}\n")
}

pub(crate) fn view(f: &TextFile, k: &Kit, back: bool, device: &Device) -> El {
    // "Open in browser" goes under the name where both do not fit, as at a large text size.
    let mut bar = super::card::bar(device).key("file-bar").flex_wrap();
    if back {
        bar = bar.child(super::icons::back(k));
    }
    let url = files::viewer(&f.origin, f.id);
    bar = bar.child(
        text(f.name.clone())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .flex_basis(k.text_size(120.0))
            .fit(k)
            .key("file-name"),
    );
    let actions = row().center_y().max_w_full().flex_wrap();
    let actions = if !matches!(f.read, Read::Failed) {
        let original = match &f.read {
            Read::Ready { original, .. } => Some(original.clone()),
            _ => None,
        };
        let name = f.name.clone();
        let phone = device.phone;
        actions.child(
            Button::new(if phone { "Share" } else { "Save a copy…" })
                .variant(ButtonVariant::Ghost)
                .disabled(original.is_none())
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    if let Some(original) = &original {
                        super::image::share::text(st, phone, &name, original.as_bytes(), tx);
                    }
                })
                .build(k)
                .key("file-save"),
        )
    } else {
        actions
    };
    bar = bar.child(
        actions.child(
            Button::new("Open in browser")
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    crate::platform::open_url(st, tx, &url)
                })
                .build(k)
                .key("file-browser"),
        ),
    );
    let page = col().key("file-body").w_full().grow(1.0).min_h(0.0);
    let body = match &f.read {
        Read::Loading => page.child(note("Loading", k)),
        Read::Failed => {
            let (origin, id) = (f.origin.clone(), f.id);
            let again = move |st: &mut State| {
                for f in open_on(st, &origin, id) {
                    f.read = Read::Loading;
                }
                fetch(st, origin.clone(), id);
            };
            page.child(note("Could not read it", k)).child(
                row().px(16.0).child(
                    Button::new("Retry")
                        .on_press(again)
                        .build(k)
                        .key("file-retry"),
                ),
            )
        }
        Read::Ready { shown, .. } if matches!(f.kind.as_str(), "markdown" | "json") => {
            let drawn = super::theme::select_tree(
                super::tables::build(
                    links::drawn(shown),
                    shown,
                    super::code::Doc::new(format!("file-{}", f.id)),
                    k,
                ),
                k,
            );
            // The scroll area keeps the window's width; the column is centred in it.
            page.scroll(ScrollSpec::default()).child(
                row().w_full().justify_center().child(
                    col()
                        .key("file-text")
                        .w_full()
                        .max_w(MOST)
                        .min_w(0.0)
                        .px(16.0)
                        .pt(24.0)
                        .pb(8.0)
                        .child(drawn),
                ),
            )
        }
        Read::Ready { original: said, .. } => page.scroll_xy().child(
            col().px(16.0).py(8.0).child(
                text(said.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .selectable(true)
                    .selection_color(super::theme::selection(k))
                    .key("file-text"),
            ),
        ),
    };
    col()
        .key("text-file")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .on_escape(|st: &mut State, _: &mut Tx| super::back(st))
        .child(bar)
        .child(super::card::rule(device, k))
        .child(body)
}

#[cfg(test)]
mod tests;
