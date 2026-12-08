//! Settings (console-api.md Amendment (13)). This holds its first row only, "Your picture" under
//! "What you see" (D-305-1); ticket 22 builds the rest of the screen around it.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::picture::Picture;
use super::{Device, Screen, State};

pub struct Settings;

/// A screen's head: Back when a screen is under it, then its title.
pub(super) fn head(title: &str, back: bool, k: &Kit) -> El {
    let mut bar = row().w_full().h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar.child(
        text(title.to_owned())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    )
}

/// Opens Settings: from the button at the top of Home under 900 points, and from the foot of
/// the left column from 900.
pub fn open(st: &mut State) {
    super::open_place(st, Screen::Settings(Settings));
}

/// Opens "Your picture", showing the owner's picture the nav last gave.
fn open_picture(st: &mut State) {
    let hash = super::home::nav(st).and_then(|n| n.picture("owner").map(str::to_owned));
    super::push(st, Screen::Picture(Picture::new(hash)));
}

pub fn view(_: &Settings, k: &Kit, back: bool, _device: &Device) -> El {
    col()
        .key("settings")
        .w_full()
        .h_full()
        .child(head("Settings", back, k))
        .child(
            text("What you see")
                .font(k.ty.small_medium)
                .color(k.c.text_faint)
                .px(16.0)
                .pt(16.0)
                .pb(4.0),
        )
        .child(
            row()
                .key("settings-picture")
                .w_full()
                .px(16.0)
                .py(10.0)
                .center_y()
                .role("button")
                .label("Your picture")
                .on_press(open_picture)
                .child(
                    text("Your picture")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .grow(1.0),
                )
                .child(text("›").font(k.ty.ui).color(k.c.text_faint).a11y_hidden()),
        )
}
