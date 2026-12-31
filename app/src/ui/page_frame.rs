//! Shared heading, notes and centred page frame for Settings and other screens.

use super::{Device, Fit as _};
use rune::{El, row, text};
use rune_kit::Kit;

/// A screen's head: Back when a screen is under it, then its title.
pub(super) fn head(title: &str, back: bool, k: &Kit) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(super::icons::back(k));
    }
    bar.child(
        text(title.to_owned())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    )
}

pub(super) fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .wrap()
        .px(16.0)
        .pt(16.0)
        .pb(4.0)
}

pub(super) fn note(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap()
        .px(16.0)
        .py(8.0)
}

/// The most a column of Settings is wide, in points at 100% text.
const COLUMN: f32 = 680.0;

/// [`COLUMN`] at the size `k` draws its text.
fn column_max(k: &Kit) -> f32 {
    COLUMN * super::text_size::grown(k)
}

/// The width `column` gives its content on `device`.
pub(super) fn column_width(k: &Kit, device: &Device) -> f32 {
    match super::card::on(device) {
        true => device.pane[0].min(column_max(k)),
        false => device.pane[0],
    }
}

/// `content`, of Settings or a screen opened from it: from 900 points centred in a column at most
/// [`COLUMN`] points wide, which grows with the text size. Narrower, it is as it was.
pub(super) fn column(content: El, k: &Kit, device: &Device) -> El {
    if !super::card::on(device) {
        return content;
    }
    row()
        .w_full()
        .shrink_by(0.0)
        .justify_center()
        .child(content.max_w(column_max(k)))
}
