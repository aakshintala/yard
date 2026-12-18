//! A content pane's card header (console-api.md, The Mac's shell, "A card"): from 900 points a
//! row 52 tall holding the title at 17, one quiet line after it and the controls at the right,
//! with a hairline under it only while the pane's content is scrolled. Each screen builds its
//! own header from these parts, so the sizes are written once; with no card (under 900 points,
//! on the iPhone) the same parts give the header the screen always had, 48 tall and its line
//! always drawn.

use rune::{El, Live, ScrollPos, TextStyle, el, text};
use rune_kit::Kit;

use super::Device;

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
}

impl Card {
    pub fn new(key: &'static str) -> Card {
        Card {
            key,
            line: Live::new(0.0),
        }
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

/// `scroll`, a pane's scrolling content, shows the line under the header while it is scrolled.
/// It adds to the observers the pane already has.
pub fn follow(scroll: El, device: &Device) -> El {
    match &device.card {
        Some(card) => {
            let line = card.line.clone();
            scroll.chain_scroll_offset(move |at: ScrollPos| {
                line.set(if at.offset[1] > 0.0 { 1.0 } else { 0.0 });
            })
        }
        None => scroll,
    }
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
