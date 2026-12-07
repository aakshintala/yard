//! Home: a placeholder over the nav read until ticket 4 draws it (D-293-1).

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Device, Screen, State, field, open_about};
use crate::client::nav::{self, Nav};
use crate::profile;

pub struct Home {
    pub origin: String,
    pub read: Read,
}

pub enum Read {
    Loading,
    Ready(Nav),
    Failed,
}

impl Home {
    pub fn loading(origin: String) -> Home {
        Home {
            origin,
            read: Read::Loading,
        }
    }

    pub fn ready(origin: String, nav: Nav) -> Home {
        Home {
            origin,
            read: Read::Ready(nav),
        }
    }
}

/// Home in the stack, wherever it is.
fn find(st: &mut State) -> Option<&mut Home> {
    st.stack.iter_mut().find_map(|s| match s {
        Screen::Home(home) => Some(home),
        _ => None,
    })
}

/// Home's read of the nav, again.
pub fn refresh(st: &mut State) {
    let Some(home) = find(st) else {
        return;
    };
    home.read = Read::Loading;
    let origin = home.origin.clone();
    super::read(st, origin, nav::get, |st, _, answer| {
        if let Some(home) = find(st) {
            home.read = answer.map_or(Read::Failed, Read::Ready);
        }
    });
}

pub fn view(home: &Home, k: &Kit, _back: bool, device: &Device) -> El {
    let bar = row()
        .w_full()
        .h(48.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Home")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .grow(1.0),
        )
        .child(
            text(home.origin.clone())
                .font(k.ty.small)
                .color(k.c.text_faint)
                .truncate()
                .key("home-origin"),
        );
    let body = match &home.read {
        Read::Loading => col().child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .key("home-loading"),
        ),
        Read::Ready(nav) => col()
            .gap(6.0)
            .child(
                text(format!("Needs you: {}", nav.needs_you))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .key("needs-you"),
            )
            .child(
                text(format!("Merged today: {}", nav.merged_today))
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            ),
        Read::Failed => col()
            .gap(12.0)
            .child(
                text(format!("Could not reach Yard at {}", home.origin))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .key("home-error"),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Try again")
                            .on_press(refresh)
                            .build(k)
                            .key("try-again"),
                    )
                    .child(
                        Button::new("Change address")
                            .variant(ButtonVariant::Ghost)
                            .on_press(field::change_address)
                            .build(k)
                            .key("change-address"),
                    ),
            ),
    };
    let mut page = col().key("home").w_full().h_full().child(bar);
    // One fixed line above the rest, which cannot be dismissed: an ended profile is an app that
    // no longer launches.
    if let Some(line) = profile::warning(device.profile, (device.now)(), device.zone) {
        page = page.child(
            row().w_full().px(16.0).pt(8.0).child(
                Button::new(line)
                    .variant(ButtonVariant::Warning)
                    .on_press(open_about)
                    .build(k)
                    .key("profile-warning"),
            ),
        );
    }
    page = page.child(body.w_full().px(16.0).pt(8.0).grow(1.0));
    if device.phone {
        page = page.child(
            row().w_full().px(16.0).pb(8.0).child(
                Button::new("About")
                    .variant(ButtonVariant::Ghost)
                    .on_press(open_about)
                    .build(k)
                    .key("about-row"),
            ),
        );
    }
    page
}
