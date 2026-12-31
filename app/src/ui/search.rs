//! Search (app.md, ticket 20; console-api.md, Amendment 2026-12-06 (11)): the field drawn as a
//! capsule, the Kind, In and From chips, the channels and roles whose names hold the words
//! (`search/named.rs`), and the threads and tickets that hold them. It opens
//! from the bottom bar's Search tab under 900 points (Amendment 2026-12-09 (23)), and from the
//! left column and Command-K from 900, where it sits in the main column, 640 points wide at most.
//!
//! The app asks [`QUIET`] seconds after the last key and draws only the answer to the last ask
//! (D-317-1): a key or a chip ends the last ask at once, so an answer to it that comes during the
//! quiet time is dropped too. A chip's picker is a sheet on the iPhone and a menu on the Mac,
//! listing what Home's nav holds when the picker opens (point 2). The next page is read when the
//! end of the list is reached, by scrolling, by focus or by the Down key (point 4). From 900
//! points Up and Down move through the rows and Return opens one (Amendment (11), Keys).

mod asking;
mod named;
mod rows;
#[cfg(test)]
mod tests;

use asking::*;
pub(crate) use asking::{Chip, Read, Search, Sessions, open};
pub(super) use asking::{escape, tick};
use rows::*;
pub(super) use rows::{key, matched};

use crate::ui::Fit as _;
use rune::{Cx, El, Key, ScrollSpec, Span, TextEdit, Tx, col, el, row, text};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextField};
use serde_json::Value;

use super::{Device, Screen, State, WIDE, channel, display_names, home, links, thread};
use crate::client::ReadError;
use crate::client::nav::Nav;
use crate::client::search::{self, Failed, Found, LONGEST, Page, Query};
use crate::client::topics;

/// How long after the last key the app asks, in seconds.
pub(crate) const QUIET: f64 = 0.2;
/// The shortest words searched, in bytes: one letter finds too much to be of use.
const SHORTEST: usize = 2;
/// The longest a result's line is drawn, in bytes, cut around its first match.
const LINE: usize = 140;
/// The widest the panel is drawn from 900 points.
const PANEL: f32 = 640.0;

/// The field's text, or `None` once Search has gone (t-1255).
fn edit(st: &mut State) -> Option<&mut TextEdit> {
    find(st).map(|s| &mut s.edit)
}

/// The field, drawn as a capsule.
fn field(s: &Search, k: &Kit) -> El {
    let input = TextField::new("Search", &s.edit)
        .selection_color(crate::ui::theme::selection(k))
        .placeholder("Search")
        .hide_label()
        .ghost()
        .on_edit_opt(edit)
        .build(k)
        .key("search-field");
    row().w_full().px(16.0).pb(8.0).child(
        row()
            .key("search-capsule")
            .w_full()
            .h(36.0)
            .px(12.0)
            .radius(18.0)
            .fill(k.c.bg_deep)
            .center_y()
            .child(input.grow(1.0)),
    )
}

/// The three chips; each opens its picker. A chip that is set has a ×, which clears it in one
/// press (Amendment (11)).
fn chips(s: &Search, k: &Kit) -> El {
    let mut out = row().w_full().px(16.0).pb(8.0).gap(8.0).flex_wrap();
    let posts = narrows_posts(s.kind.as_ref().map(|(v, _)| v.as_str()));
    for chip in [Chip::Kind, Chip::In, Chip::From]
        .into_iter()
        .filter(|c| posts || *c == Chip::Kind)
    {
        let set = s.label(chip);
        let shown = match set {
            Some(l) => format!("{}: {l}", chip.title()),
            None => chip.title().to_owned(),
        };
        // "Kind: Channels and roles" is wider than a phone at the largest text, so it wraps:
        // `ui::wrapping`, with the kit's key left on the label.
        let label = shown.clone();
        let button = Button::new(shown)
            .variant(if set.is_some() {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Outline
            })
            .on_press(move |st: &mut State| {
                if let Some(s) = find(st) {
                    s.picker = Some(chip);
                }
            })
            .label_with(move |font, ink| {
                let words = text(label).key("label").font(font).color(ink);
                words.wrap().min_w(0.0)
            })
            .build(k)
            .h_fit()
            .min_h(k.text_size(24.0))
            .min_w(0.0)
            .shrink()
            .key(format!("chip-{}", chip.name()));
        let mut one = row().gap(2.0).center_y().min_w(0.0).shrink().child(
            Menu::new(format!("chip-{}", chip.name()))
                .trigger(button)
                .open(s.picker == Some(chip))
                .build_trigger(k)
                .min_w(0.0)
                .shrink(),
        );
        if set.is_some() {
            one = one.child(
                super::icons::glyph(&super::icons::CLOSE, format!("Clear {}", chip.title()))
                    .on_press(move |st: &mut State| choose(st, chip, None))
                    .build(k)
                    .key(format!("chip-{}-clear", chip.name())),
            );
        }
        out = out.child(one);
    }
    out
}

/// The chips set, as the empty list names them.
fn chips_line(s: &Search) -> Option<String> {
    let posts = narrows_posts(s.kind.as_ref().map(|(v, _)| v.as_str()));
    let set: Vec<String> = [Chip::Kind, Chip::In, Chip::From]
        .into_iter()
        .filter(|c| posts || *c == Chip::Kind)
        .filter_map(|c| s.label(c).map(|l| format!("{}: {l}", c.title())))
        .collect();
    (!set.is_empty()).then(|| set.join(" · "))
}

fn note(words: &str, key: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .px(16.0)
        .key(key.to_owned())
}

/// The console's results, which read the next page on reaching their end. `grouped` says that
/// channels or roles stand above them.
fn found(s: &Search, k: &Kit, grouped: bool, now: i64) -> Vec<El> {
    let typed = s.asked.words.clone();
    let words = thread::words(&typed);
    let mut rows = Vec::new();
    match s.read {
        Read::Idle => {}
        Read::TooLong => rows.push(note("Search is limited to 200 bytes", "search-too-long", k)),
        Read::Loading => rows.push(note("Loading", "search-loading", k)),
        Read::SignIn => rows.push(super::session::search_sign_in(k, retry)),
        Read::Failed => rows.push(
            col()
                .px(16.0)
                .gap(8.0)
                .child(
                    text("Could not search")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("search-error"),
                )
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(retry)
                            .build(k)
                            .key("search-try-again"),
                    ),
                ),
        ),
        Read::Ready if s.results.is_empty() => {
            if !grouped {
                rows.extend(nothing(s, k));
            }
        }
        Read::Ready => {
            let last = s.results.len() - 1;
            // The group's rows stand before these in what Up and Down walk.
            let before = s.group_keys().len();
            for (i, f) in s.results.iter().enumerate() {
                let mut r = result(f, &words, &typed, s.sel == Some(before + i), k, now);
                if i == last {
                    // The last row reached by VoiceOver or the keyboard reads the next page.
                    r = r.on_focus_change(|st: &mut State, focused, _| {
                        if focused {
                            more(st)
                        }
                    });
                }
                if i > 0 {
                    // Rows are ruled: a line between one and the next.
                    rows.push(
                        el().key(format!("search-rule-{i}"))
                            .w_full()
                            .h(1.0)
                            .fill(k.c.border_muted)
                            .a11y_hidden(),
                    );
                }
                rows.push(r);
            }
            if s.more {
                rows.push(note("Loading", "search-more", k));
            }
            if s.more_failed {
                rows.push(
                    col()
                        .px(16.0)
                        .py(8.0)
                        .gap(8.0)
                        .child(
                            text("Could not load more")
                                .font(k.ty.ui)
                                .color(k.c.text_base)
                                .key("search-more-error"),
                        )
                        .child(
                            row().child(
                                Button::new("Try again")
                                    .on_press(retry_more)
                                    .build(k)
                                    .key("search-more-retry"),
                            ),
                        ),
                );
            }
        }
    }
    if matches!(s.read, Read::Ready) {
        match s.sessions {
            Sessions::Ok => {}
            Sessions::SignIn => rows.push(super::session::search_sign_in(k, retry_sessions)),
            Sessions::Failed => rows.push(super::session::search_failed(k, retry_sessions)),
        }
    }
    rows
}

/// What says that nothing was found, and the chips set.
fn nothing(s: &Search, k: &Kit) -> Vec<El> {
    let mut out = vec![note("Nothing matches", "search-empty", k)];
    if let Some(line) = chips_line(s) {
        out.push(small(line, k).px(16.0).pt(4.0).key("search-empty-chips"));
    }
    out
}

/// The channels and roles, then what the console found.
fn list(s: &Search, k: &Kit, now: i64) -> El {
    let mut rows = col().w_full().pb(16.0);
    let group = named::view(s, k);
    let grouped = group.is_some();
    if let Some(group) = group {
        rows = rows.child(group);
    }
    let below = match s.places_alone() {
        // The console is not searched.
        true if s.named().is_some_and(<[_]>::is_empty) => nothing(s, k),
        true => Vec::new(),
        false => found(s, k, grouped, now),
    };
    if grouped && !below.is_empty() {
        rows = rows.child(
            el().key("search-named-rule")
                .w_full()
                .h(1.0)
                .fill(k.c.border_muted)
                .a11y_hidden(),
        );
    }
    for one in below {
        rows = rows.child(one);
    }
    col()
        .key("search-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_scroll_tail_gap(48.0, |st: &mut State, far| {
            if !far {
                more(st)
            }
        })
        .child(rows)
}

pub(crate) fn view(s: &Search, k: &Kit, back: bool, device: &Device) -> El {
    let panel = col()
        .w_full()
        .h_full()
        .child(super::settings::head("Search", back && device.phone, k))
        .child(field(s, k))
        .child(chips(s, k))
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
        .child(list(s, k, (device.now)()));
    row()
        .key("search")
        .w_full()
        .h_full()
        .justify_center()
        .child(panel.max_w(PANEL))
}

/// The open chip's picker: a menu under the chip from 900 points, else a sheet.
pub(super) fn picker(st: &State, k: &Kit, width: f32, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some(s) = shown(st) else {
        return;
    };
    let Some(chip) = s.picker else {
        return;
    };
    let held = s.label(chip).map(str::to_owned);
    let mut choices = vec![(None, "Any".to_owned())];
    choices.extend(
        Search::options(chip, home::nav_now(st))
            .into_iter()
            .map(|(v, l)| (Some((v, l.clone())), l)),
    );
    let name = chip.name();
    if width >= WIDE {
        let mut menu = Menu::new(format!("chip-{name}"))
            .open(true)
            .on_close(close_picker);
        for (n, (value, label)) in choices.into_iter().enumerate() {
            let checked = held.as_deref() == value.as_ref().map(|(_, l)| l.as_str());
            menu = menu.item(
                MenuItem::new(label)
                    .key(format!("pick-{name}-{n}"))
                    .checked(checked)
                    .on_select(move |st: &mut State| choose(st, chip, value.clone())),
            );
        }
        menu.build_overlay(k, layer);
        return;
    }
    // The list takes what the title leaves of the screen, and scrolls inside it.
    let mut body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .pb(16.0)
        .scroll(ScrollSpec::default());
    for (n, (value, label)) in choices.into_iter().enumerate() {
        let checked = held.as_deref() == value.as_ref().map(|(_, l)| l.as_str());
        body = body.child(
            row()
                .key(format!("pick-{name}-{n}"))
                .w_full()
                .px(16.0)
                .py(10.0)
                .center_y()
                .role("button")
                .label(label.clone())
                .on_press(move |st: &mut State| choose(st, chip, value.clone()))
                .child(text(label).font(k.ty.ui).color(k.c.text_base).grow(1.0))
                .children(checked.then(|| {
                    super::icons::mark(&super::icons::CHECK, super::icons::GLYPH, k.c.text_base)
                })),
        );
    }
    Dialog::new(format!("picker-{name}"), chip.title())
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .child(body)
        .on_close(close_picker)
        .build(k, layer);
    super::dialog_surface::keep_clear(cx, super::dialog_surface::MARGIN, layer);
}

/// What the tests wait on.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    shown(st).is_some_and(|s| s.due.is_none() && !matches!(s.read, Read::Loading) && !s.more)
}
