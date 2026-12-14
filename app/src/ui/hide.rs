//! A channel's header (console-api.md, Channels, Hide and Finding it): "Hide" under More on a
//! piece of work or stream that shows in the sidebar, "Show in sidebar" on one that is hidden.
//! General and a role's page have neither. Both send `POST /api/works/{slug}/hidden`, a session
//! write.

use rune::{El, Tx};
use rune_kit::{Button, ButtonVariant, Kit, Menu, MenuItem};
use serde_json::json;

use super::channel::{Channel, Place};
use super::{Screen, State, home};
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

/// The header: Back, the title, then More with Hide, or "Show in sidebar", and the line a refused
/// write leaves.
pub(super) fn head(c: &Channel, back: bool, k: &Kit) -> El {
    let mut bar = super::settings::head(&c.place.title(), back, k);
    let Some((slug, hidden)) = work(c) else {
        return bar;
    };
    let slug = slug.to_owned();
    if hidden {
        let show = Button::new("Show in sidebar")
            .variant(ButtonVariant::Outline)
            .disabled(c.hiding)
            .on_press(move |st: &mut State| set(st, slug.clone(), false, false))
            .build(k)
            .key("channel-show");
        // Beside the title at the default size; under it when larger text leaves it no room.
        if k.text_scale() > 1.0 {
            return rune::col()
                .w_full()
                .child(bar)
                .child(rune::row().w_full().px(16.0).pb(8.0).child(show));
        }
        bar = bar.child(show);
    } else {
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

/// More's menu, over the channel.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if !st.channel_more {
        return;
    }
    let Some((slug, false)) = shown(st).and_then(work) else {
        return;
    };
    let slug = slug.to_owned();
    Menu::new("channel-menu")
        .open(true)
        .on_close(|st: &mut State| st.channel_more = false)
        .item(
            MenuItem::new("Hide")
                .key("channel-hide")
                .on_select(move |st: &mut State| {
                    st.channel_more = false;
                    set(st, slug.clone(), true, false);
                }),
        )
        .build_overlay(k, layer);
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
