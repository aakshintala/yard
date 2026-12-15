//! A role's page as one conversation (console-api.md, Direct; app.md, Direct): the posts of the
//! role's standing topic with the owner are drawn as the conversation's own messages, in time
//! order, with no fold and no thread screen, and the standing topic's root, `yardd`'s opening
//! note, is not drawn. A thread split out of it stays an entry with its fold, at its root's `at`
//! (D-844-1).

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{hm, home, mark_of};
use crate::client::nav::Nav;
use crate::client::thread::{self, Post};
use crate::client::topics::{Page, Row};
use crate::client::{Fetch, ReadError};
use crate::ui::Fit as _;

/// What a read of the standing topic found: its posts after the root, and the newest post the
/// owner was then told of as seen.
pub(super) struct Standing {
    pub posts: Result<Vec<Post>, ReadError>,
    pub marked: Option<u64>,
}

/// Reads the standing topic `page` names, when it names one, and tells `yardd` the owner has
/// seen its newest post when that is past `marked`: the conversation on screen shows it.
pub(super) fn read(
    fetch: &dyn Fetch,
    origin: &str,
    page: &Page,
    marked: u64,
) -> Option<Standing> {
    let id = page.standing?;
    let posts = thread::get(fetch, origin, id).map(|t| t.posts.into_iter().skip(1).collect());
    let newest = posts
        .as_ref()
        .ok()
        .and_then(|p: &Vec<Post>| p.last())
        .map_or(0, |p| p.id);
    let marked = (newest > marked && thread::seen(fetch, origin, id, newest).is_ok())
        .then_some(newest);
    Some(Standing { posts, marked })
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

/// One message: who wrote it, the time, its text and its files. It opens nothing.
pub(super) fn message(p: &Post, origin: &str, nav: Option<&Nav>, k: &Kit) -> El {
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
        .child(text(p.text.clone()).font(k.ty.ui).color(k.c.text_base).wrap());
    if let Some(files) = crate::ui::image::on_post(origin, &p.files, k) {
        body = body.child(files);
    }
    row()
        .key(format!("message-{}", p.id))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .child(mark_of(nav, &p.sender, 28.0, k))
        .child(body)
}

#[cfg(test)]
#[path = "direct_tests.rs"]
mod tests;
