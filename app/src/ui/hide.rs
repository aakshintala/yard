//! A channel's header (console-api.md, Channels, Hide and Finding it, and The channel's shelf):
//! the Shelf glyph from 900 points, "Shelf" as More's first line under 900; "Hide" under More on
//! a piece of work or stream that shows in the sidebar, "Show in sidebar" on one that is hidden.
//! A role's page has none of them. Both send `POST /api/works/{slug}/hidden`, a session
//! write.

use rune::{El, Tx};
use rune_kit::{Button, ButtonVariant, Kit, Menu, MenuItem};
use serde_json::json;

use super::channel::{Channel, Place};
use super::{Device, Screen, State, home, icons, shelf};
use crate::client::nav::{self, Nav};
use crate::client::picture::{self, WriteError};
use crate::client::topics;
use crate::client::{Method, ReadError};

/// The channel's work slug and whether it is hidden, when it can be hidden.
fn work(c: &Channel) -> Option<(&str, bool)> {
    let Place::Channel(topics::Channel::Work(slug), _) = &c.place else {
        return None;
    };
    let hidden = c
        .nav
        .as_ref()?
        .works
        .iter()
        .find(|w| &w.slug == slug)?
        .hidden;
    Some((slug, hidden))
}

/// The header: Back, the title, then from 900 points the Shelf glyph, pressed while the shelf
/// is on top; then More, whose menu holds Shelf under 900 points and Hide on a work that shows,
/// or "Show in sidebar" on one that is hidden; and the line a refused write leaves.
pub(super) fn head(c: &Channel, back: bool, k: &Kit, device: &Device) -> El {
    let mut bar = super::channel::head(c, back, k, device);
    let Place::Channel(channel, name) = &c.place else {
        return bar;
    };
    let in_card = super::card::on(device);
    if in_card {
        let (channel, name) = (channel.clone(), name.clone());
        bar = bar.child(
            icons::glyph(&icons::SHELF, "Shelf")
                .pressed(c.shelf_open)
                .on_press(move |st: &mut State| shelf::toggle(st, channel.clone(), name.clone()))
                .build(k)
                .key("channel-shelf"),
        );
    }
    let hidden = work(c).map(|(slug, hidden)| (slug.to_owned(), hidden));
    // Under 900 points More holds Shelf; from 900 only Hide, on a work that shows.
    if !in_card || matches!(hidden, Some((_, false))) {
        let more = Button::new("More")
            .variant(ButtonVariant::Ghost)
            .disabled(c.hiding)
            .on_press(|st: &mut State| st.channel_more = !st.channel_more)
            .build(k)
            .key("channel-more");
        bar = bar.child(
            Menu::new("channel-menu")
                .trigger(more)
                .open(false)
                .build_trigger(k),
        );
    }
    if let Some((slug, true)) = hidden {
        let show = Button::new("Show in sidebar")
            .variant(ButtonVariant::Outline)
            .disabled(c.hiding)
            .on_press(move |st: &mut State| set(st, slug.clone(), false, false))
            .build(k)
            .key("channel-show");
        // Beside the title where both fit whole; under it where they do not.
        bar = bar.flex_wrap().child(show);
    }
    bar
}

/// The open channel the header is drawn for: the last one open.
fn shown(st: &State) -> Option<&Channel> {
    st.open()
        .filter_map(|s| match s {
            Screen::Channel(c) => Some(c),
            _ => None,
        })
        .last()
}

/// More's menu, over the channel: Shelf under 900 points, then Hide on a work that shows.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if !st.channel_more {
        return;
    }
    let Some(c) = shown(st) else { return };
    let Place::Channel(channel, name) = &c.place else {
        return;
    };
    let narrow = st.width.get() < super::WIDE;
    let hide = work(c)
        .filter(|(_, hidden)| !hidden)
        .map(|(slug, _)| slug.to_owned());
    if !narrow && hide.is_none() {
        return;
    }
    let mut menu = Menu::new("channel-menu")
        .open(true)
        .on_close(|st: &mut State| st.channel_more = false);
    if narrow {
        let (channel, name) = (channel.clone(), name.clone());
        menu = menu.item(MenuItem::new("Shelf").key("channel-menu-shelf").on_select(
            move |st: &mut State| {
                st.channel_more = false;
                shelf::toggle(st, channel.clone(), name.clone());
            },
        ));
    }
    if let Some(slug) = hide {
        menu = menu.item(MenuItem::new("Hide").key("channel-hide").on_select(
            move |st: &mut State| {
                st.channel_more = false;
                set(st, slug.clone(), true, false);
            },
        ));
    }
    menu.build_overlay(k, layer);
}

/// Marks `slug`'s write as out, or not, on the fence and on each open channel of it.
fn hold(st: &mut State, slug: &str, on: bool) {
    st.hiding.retain(|s| s != slug);
    if on {
        st.hiding.push(slug.to_owned());
    }
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s
            && work(c).is_some_and(|(w, _)| w == slug)
        {
            c.hiding = on;
        }
    }
}

/// Every open channel of `slug` shows `hidden`; Home's next read moves its row.
fn apply(st: &mut State, slug: &str, hidden: bool) {
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s
            && let Some(w) = c
                .nav
                .as_mut()
                .and_then(|n| n.works.iter_mut().find(|w| w.slug == slug))
        {
            w.hidden = hidden;
        }
    }
    home::refresh(st);
}

/// Sends `hidden` for `slug`; `again` when it is the one sent by itself after sign-in. One write
/// is out for a work at a time: a press while one is, is ignored, so a late answer can not undo
/// the owner's last press.
pub(super) fn set(st: &mut State, slug: String, hidden: bool, again: bool) {
    if st.hiding.contains(&slug) {
        return;
    }
    let Some(origin) = st.kept() else { return };
    hold(st, &slug, true);
    let url = format!("{origin}/api/works/{slug}/hidden");
    let work = move |fetch: &dyn crate::client::Fetch| {
        picture::write(
            fetch,
            Method::Json,
            &url,
            json!({ "hidden": hidden }).to_string().as_bytes(),
        )
    };
    let named = slug.clone();
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        done(st, named, hidden, answer.map(|_| ()), again)
    });
    if !started {
        done(st, slug, hidden, Err(WriteError::NoAnswer), again);
    }
}

fn done(st: &mut State, slug: String, hidden: bool, answer: Result<(), WriteError>, again: bool) {
    let line = match answer {
        Ok(()) => {
            hold(st, &slug, false);
            apply(st, &slug, hidden);
            None
        }
        Err(WriteError::SignIn) if !again => {
            hold(st, &slug, false);
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    set(st, slug, hidden, true);
                } else {
                    said(st, Some(WriteError::SignIn.line()));
                }
            });
            super::signin::refused(st, then);
            return;
        }
        // The write may have been taken with only its answer lost: read the nav, and leave the
        // work held and the result unsaid until that read lands.
        Err(WriteError::NoAnswer) => {
            check(st, slug, hidden);
            Some("Yard did not answer. Checking whether it took this".into())
        }
        Err(e) => {
            hold(st, &slug, false);
            Some(e.line())
        }
    };
    said(st, line);
}

/// Reads the nav after a write that got no answer, and shows what it says of `slug`.
fn check(st: &mut State, slug: String, hidden: bool) {
    let origin = st.kept();
    let started = origin.clone().is_some_and(|origin| {
        let named = slug.clone();
        super::run(
            st,
            move |fetch| nav::get(fetch, &origin),
            move |st, nav, _: &mut Tx| settle(st, named, hidden, nav),
        )
    });
    if !started {
        settle(st, slug, hidden, Err(ReadError::NoAnswer));
    }
}

/// What the check found: the state the console reports, and the owner told whether the press
/// took or not.
fn settle(st: &mut State, slug: String, hidden: bool, nav: Result<Nav, ReadError>) {
    hold(st, &slug, false);
    let now = nav
        .ok()
        .and_then(|n| n.works.into_iter().find(|w| w.slug == slug))
        .map(|w| w.hidden);
    let line = match now {
        Some(now) => {
            apply(st, &slug, now);
            (now != hidden).then(|| WriteError::NoAnswer.line())
        }
        None => Some("Yard did not answer, and whether it took this is not known".into()),
    };
    said(st, line);
}

/// Puts the line under the open channel's header, as a refused send does.
fn said(st: &mut State, line: Option<String>) {
    if let Some(Screen::Channel(c)) = st
        .screens
        .iter_mut()
        .rev()
        .map(|(_, s)| s)
        .find(|s| matches!(s, Screen::Channel(_)))
    {
        c.line = line;
    }
}
