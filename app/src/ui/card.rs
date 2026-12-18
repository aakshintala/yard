//! A content pane's card header (console-api.md, The Mac's shell, "A card"): from 900 points a
//! row 52 tall holding the title at 17, one quiet line after it and the controls at the right,
//! with a hairline under it only while the pane's content is scrolled. Each screen builds its
//! own header from these parts, so the sizes are written once; with no card (under 900 points,
//! on the iPhone) the same parts give the header the screen always had, 48 tall and its line
//! always drawn.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use rune::{El, Live, ScrollPos, TextStyle, el, text};
use rune_kit::Kit;

use super::Device;
use super::Fit as _;

/// The header row's height in a card.
pub const HEAD: f32 = 52.0;
/// The title's size in a card.
const TITLE: f32 = 17.0;

/// A pane drawn as a card: the line under its header, whose opacity follows the scroll of the
/// pane's content. It lives in the state, so it holds across the views drawn between two frames.
#[derive(Clone)]
pub struct Card {
    /// The line's key: the two cards beside each other need two.
    pub key: &'static str,
    pub line: Live<f32>,
    /// Which of the pane's scrolling areas are scrolled, one bit each ([`follow`] and
    /// [`follow_beside`]): the line shows while any is.
    scrolled: Arc<AtomicU8>,
    /// Which of those areas the view being built draws; [`Card::settle`] reads and clears it.
    seen: Arc<AtomicU8>,
}

impl Card {
    pub fn new(key: &'static str) -> Card {
        Card {
            key,
            line: Live::new(0.0),
            scrolled: Arc::default(),
            seen: Arc::default(),
        }
    }

    /// Called once the pane's view is built: an area it did not draw (the facts rail a narrower
    /// page folds inline, a pane replaced by another) is no longer scrolled, so its bit is
    /// dropped and the line follows what is drawn. An area that is drawn reports its own offset
    /// in the frame that draws it.
    pub fn settle(&self) {
        let seen = self.seen.swap(0, Ordering::Relaxed);
        let now = self.scrolled.fetch_and(seen, Ordering::Relaxed) & seen;
        self.line.set(if now != 0 { 1.0 } else { 0.0 });
    }
}

/// Whether this pane is drawn as a card.
pub fn on(device: &Device) -> bool {
    device.card.is_some()
}

/// The header row, before its parts.
pub fn bar(device: &Device) -> El {
    rune::row()
        .w_full()
        .min_h(if on(device) { HEAD } else { 48.0 })
        .px(16.0)
        .gap(8.0)
        .center_y()
}

/// The title's text: 17 in a card, the body's medium weight as it always was elsewhere.
pub fn title(words: impl Into<String>, device: &Device, k: &Kit) -> El {
    let font = if on(device) {
        TextStyle {
            size: k.text_size(TITLE),
            ..k.ty.body_medium
        }
    } else {
        k.ty.body_medium
    };
    text(words.into()).font(font).color(k.c.text_base)
}

/// The line under the header: always drawn with no card; in one, drawn while the content is
/// scrolled ([`follow`]).
pub fn rule(device: &Device, k: &Kit) -> El {
    let line = el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden();
    match &device.card {
        Some(card) => line.key(card.key).live_opacity(&card.line),
        None => line,
    }
}

/// The pane's quiet line after its title: in a card only; with none the screen has no such line.
pub fn quiet(words: impl Into<String>, device: &Device, k: &Kit) -> Option<El> {
    on(device).then(|| {
        text(words.into())
            .font(k.ty.small)
            .color(k.c.text_faint)
            .fit(k)
    })
}

/// The quiet line while the pane's read is not in: "Loading" or, once it failed, the error. A
/// header holds a line at every moment (console-api.md, "A card"); `None` outside a card.
pub fn waiting(failed: bool, device: &Device, k: &Kit) -> Option<El> {
    quiet(
        if failed {
            "Could not read it"
        } else {
            "Loading"
        },
        device,
        k,
    )
    .map(|line| line.key("header-wait"))
}

/// The title and, after it on the same line, the quiet line, taking the room the controls leave.
pub fn words(title: El, quiet: Option<El>) -> El {
    // No line (not a card, or nothing to say yet): the title alone takes the room, as before.
    let Some(quiet) = quiet else {
        return title.grow(1.0).min_w(0.0);
    };
    rune::row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(title)
        .child(quiet)
}

/// `scroll`, a pane's scrolling content, shows the line under the header while it is scrolled.
/// It adds to the observers the pane already has.
pub fn follow(scroll: El, device: &Device) -> El {
    track(scroll, device, 1)
}

/// [`follow`] for a second area that scrolls beside the first, as a ticket's facts do.
pub fn follow_beside(scroll: El, device: &Device) -> El {
    track(scroll, device, 2)
}

fn track(scroll: El, device: &Device, bit: u8) -> El {
    match &device.card {
        Some(card) => {
            let line = card.line.clone();
            let held = card.scrolled.clone();
            card.seen.fetch_or(bit, Ordering::Relaxed);
            scroll.chain_scroll_offset(move |at: ScrollPos| {
                let now = if at.offset[1] > 0.0 {
                    held.fetch_or(bit, Ordering::Relaxed) | bit
                } else {
                    held.fetch_and(!bit, Ordering::Relaxed) & !bit
                };
                line.set(if now != 0 { 1.0 } else { 0.0 });
            })
        }
        None => scroll,
    }
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
