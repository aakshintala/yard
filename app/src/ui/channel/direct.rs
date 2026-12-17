//! A role's page as one conversation (console-api.md, Direct; app.md, Direct): the top-level
//! posts of the role's standing topic with the owner are drawn as the conversation's own
//! messages, in time order, each with Reply, and the standing topic's root, `yardd`'s opening
//! note, is not drawn. A message with a thread is an entry with its fold and its own thread
//! screen, at its own place in time (D-998-1). A thread split out of it stays an entry with its
//! fold, at its root's `at` (D-844-1).

use rune::{El, col, el, row, text};
use rune_kit::{Kit, Markdown};
use rune_kit::markdown::MissingImage;

use super::entry::entry;
use super::{find, hm, home, mark_of};
use crate::client::nav::Nav;
use crate::client::thread::{self, Post};
use crate::client::topics::{DmThread, Page, Row};
use crate::client::{Fetch, ReadError};
use crate::ui::{Fit as _, State, links};

/// What a read of the standing topic found: its top-level posts after the root.
pub(super) struct Standing {
    pub posts: Result<Vec<Post>, ReadError>,
}

/// Reads the standing topic `page` names, when it names one. It tells `yardd` nothing: the owner
/// has seen a post once it is on screen ([`shown`]).
pub(super) fn read(fetch: &dyn Fetch, origin: &str, page: &Page) -> Option<Standing> {
    let id = page.standing?;
    // A post in a message's thread is drawn in that thread, not in the conversation (D-998-1).
    let posts = thread::get(fetch, origin, id).map(|t| {
        t.posts
            .into_iter()
            .skip(1)
            .filter(|p| p.thread.is_none())
            .collect()
    });
    Some(Standing { posts })
}

/// The message `id` was laid out at `rect`.
fn laid(st: &mut State, id: u64, rect: [f32; 4]) {
    if let Some(c) = find(st) {
        c.foot = Some((id, rect));
    }
    check(st);
}

/// Whether the conversation's newest message, as last laid out, has its foot within the list's
/// viewport: then the owner can see it, and `yardd` is told so (console-api.md, Direct). A post
/// off screen, or one that arrived while the owner read further up, stays unread. Checked when
/// the message or the viewport is laid out, whichever comes second.
pub(super) fn check(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    let newest = c.messages.last().map(|p| p.id);
    let (Some([_, top, _, vh]), Some((id, [_, y, _, h]))) = (c.view, c.foot)
    else {
        return;
    };
    let foot = y + h;
    if newest == Some(id) && foot >= top && foot <= top + vh + 1.0 {
        mark(st);
    }
}

/// Tells `yardd` the newest standing post is seen, when it has not been told. One tell is out at
/// a time; a failed one is made again the next time the post is laid out.
fn mark(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    let (Some(id), Some(post)) = (c.standing, c.messages.last().map(|p| p.id)) else {
        return;
    };
    if c.marking || post <= c.marked {
        return;
    }
    c.marking = true;
    let (place, origin) = (c.place.clone(), c.origin.clone());
    let started = crate::ui::run(
        st,
        move |fetch| thread::seen(fetch, &origin, id, post),
        move |st, answer, _| {
            if let Some(c) = find(st).filter(|c| c.place == place) {
                c.marking = false;
                if answer.is_ok() {
                    c.marked = c.marked.max(post);
                }
            }
        },
    );
    if !started && let Some(c) = find(st) {
        c.marking = false;
    }
}

/// A thread row, or a message of the standing topic, in the order they are drawn.
pub(super) enum Item<'a> {
    Thread(&'a Row),
    Message(&'a Post),
}

impl Item<'_> {
    pub fn at(&self) -> i64 {
        match self {
            Item::Thread(r) => r.at,
            Item::Message(p) => p.at,
        }
    }
}

/// The rows, in the order they were read, with the messages placed among them by time: a row
/// sits at its root's `at`, so a reply in a split thread does not move it (D-844-1).
pub(super) fn merged<'a>(rows: &'a [Row], messages: &'a [Post]) -> Vec<Item<'a>> {
    let mut out = Vec::with_capacity(rows.len() + messages.len());
    let mut posts = messages.iter().peekable();
    for r in rows {
        while let Some(p) = posts.next_if(|p| p.at < r.at) {
            out.push(Item::Message(p));
        }
        out.push(Item::Thread(r));
    }
    out.extend(posts.map(Item::Message));
    out
}

/// What the thread screen of message `p` is called: its first line.
fn title(p: &Post) -> String {
    p.headline
        .clone()
        .unwrap_or_else(|| p.text.lines().next().unwrap_or_default().to_owned())
}

/// Message `p` with its thread `t`, as the entry a split thread is drawn as.
fn as_row(p: &Post, t: &DmThread) -> Row {
    Row {
        id: p.id,
        title: title(p),
        state: "open".to_owned(),
        at: p.at,
        last_at: t.last_at,
        from: Some(p.sender.clone()),
        replies: t.replies,
        owes: Vec::new(),
        root_text: p.text.clone(),
        root_more: false,
        root_files: p.files.clone(),
        repliers: t.repliers.clone(),
        unread: t.unread > 0,
    }
}

/// Reply under a message: opens the thread rooted at it, whose box replies there (D-998-1).
fn reply(p: &Post, k: &Kit) -> El {
    let (id, title) = (p.id, title(p));
    // In a row, so the control is as wide as its word, not the column.
    row().child(text("Reply")
        .font(k.ty.small_medium)
        .color(k.c.text_muted)
        .key(format!("reply-{id}"))
        .role("button")
        .label("Reply")
        .on_press(move |st: &mut State| {
            if let Some(origin) = st.kept() {
                crate::ui::thread::open(st, origin, id, title.clone());
            }
        }))
}

/// One message: who wrote it, the time, its text, its files and Reply. A message with a thread
/// (`fold`) is drawn as its thread's entry, with the fold, and a press opens the thread.
pub(super) fn message(
    p: &Post,
    fold: Option<&DmThread>,
    newest: bool,
    origin: &str,
    nav: Option<&Nav>,
    k: &Kit,
) -> El {
    let out = match fold {
        Some(t) => el().w_full().child(entry(&as_row(p, t), origin, nav, k)),
        None => alone(p, origin, nav, k),
    };
    if !newest {
        return out;
    }
    // Nothing drawn depends on the tell, so a scroll commits no new view for it.
    let id = p.id;
    out.on_layout_tx(move |st: &mut State, rect, tx| {
        laid(st, id, rect);
        tx.live_only();
    })
}

/// A message with no thread.
fn alone(p: &Post, origin: &str, nav: Option<&Nav>, k: &Kit) -> El {
    let head = row()
        .gap(8.0)
        .center_y()
        .child(
            text(home::name(&p.sender))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .fit(k),
        )
        .child(text(hm(p.at)).font(k.ty.small).color(k.c.text_faint));
    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(head)
        .child(markdown(p, nav, k));
    if let Some(files) = crate::ui::image::on_post(origin, &p.files, k) {
        body = body.child(files);
    }
    body = body.child(reply(p, k));
    row()
        .key(format!("message-{}", p.id))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .child(mark_of(nav, &p.sender, 28.0, k))
        .child(body)
}

/// A post's text as the thread draws it: Markdown, with each reference a link to its thing.
fn markdown(p: &Post, nav: Option<&Nav>, k: &Kit) -> El {
    let shown = links::link(&p.text, &links::Known::of(nav, None, p.repo.as_deref()));
    el().key(format!("body-{}", p.id)).w_full().min_w(0.0).child(
        Markdown::new(&shown)
            .scroll_wide(true)
            .html_as_text(true)
            .wrap_anywhere(true)
            .missing_image(MissingImage::AltText)
            .selectable(true)
            .on_link_tx(links::press)
            .build(k),
    )
}

#[cfg(test)]
#[path = "direct_tests.rs"]
mod tests;
