//! A stand-up's thread (app.md, A stand-up): its summary, or the line in its place, then the
//! row "What the roles wrote" with what is under it, then every post that never folds; and where
//! the thread opens (console-api.md, Stand-ups).
//! Edit it for: How a stand-up's thread is laid out, what its row unfolds, or where it opens.

use rune::{El, Tx, col, el, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Read, Thread, find, posts};
use crate::client::thread::{self as client, Post, Standup};
use crate::ui::State;
use crate::ui::icons::{DOWN, UP, mark};

/// Stands for the summary of an open stand-up.
const WAITING: &str = "The roles are reading each other's reports. A summary follows.";
/// Stands for it once the stand-up closed with none.
const NO_SUMMARY: &str = "This stand-up ended without a summary.";

/// Just above the summary or its line: where the thread opens while there is something to read
/// there, and what keeps its place as older posts show under it.
pub(super) const TOP: &str = "standup-top";
/// The row "What the roles wrote".
const ROW: &str = "standup-roles";

/// The posts of a stand-up's thread, `window` being those the thread shows now. The summary and
/// the folded posts are drawn whatever the window holds.
pub(super) fn view(
    t: &Thread,
    thread: &client::Thread,
    standup: &Standup,
    window: &[Post],
    k: &Kit,
    phone: bool,
    now: i64,
) -> El {
    let summary = standup.summary.as_ref().map(|s| s.id);
    let apart = |p: &Post| p.folded || Some(p.id) == summary;
    // The day of the post last drawn, so a day is named once across the parts.
    let mut above = None;
    let mut headed = None;
    let mut head = col().key("standup-head").w_full();
    head = match summary {
        Some(id) => head.child(posts(
            t,
            &thread.posts,
            |p| p.id == id,
            &mut above,
            &mut headed,
            k,
            phone,
            now,
        )),
        None => head.child(
            text(if standup.ended_without_summary {
                NO_SUMMARY
            } else {
                WAITING
            })
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap()
            .w_full()
            .pt(12.0)
            .pb(4.0)
            .key("standup-line"),
        ),
    };
    let mut out = col()
        .w_full()
        .gap(2.0)
        .child(el().key(TOP).w_full().h(1.0).a11y_hidden())
        .child(head);
    if standup.folded > 0 {
        out = out.child(row(t, standup.folded, k));
        if t.roles_open {
            out = out.child(posts(
                t,
                &thread.posts,
                |p| p.folded,
                &mut above,
                &mut headed,
                k,
                phone,
                now,
            ));
        }
    }
    out.child(posts(
        t,
        window,
        |p| !apart(p),
        &mut above,
        &mut headed,
        k,
        phone,
        now,
    ))
}

/// The row that opens and closes what the roles wrote, its chevron saying which. It stays where
/// it is on the screen, so the posts open under it.
fn row(t: &Thread, count: u64, k: &Kit) -> El {
    let id = t.id;
    let noun = if count == 1 { "post" } else { "posts" };
    let label = format!("What the roles wrote · {count} {noun}");
    let chevron = if t.roles_open { &UP } else { &DOWN };
    let button = Button::new(label.clone())
        .label_with(move |font, ink| {
            rune::row()
                .gap(6.0)
                .items_center()
                .min_w(0.0)
                .child(text(label).font(font).color(ink).wrap().min_w(0.0))
                .child(mark(chevron, 16.0, ink))
        })
        .variant(ButtonVariant::Ghost)
        .on_press(move |st: &mut State, tx: &mut Tx| {
            if let Some(t) = find(st, id) {
                t.roles_open = !t.roles_open;
                tx.keep_on_screen(ROW);
            }
        })
        .build(k)
        .h_fit()
        .min_h(k.text_size(24.0))
        .min_w(0.0)
        .shrink()
        .key(ROW)
        .expanded(t.roles_open);
    rune::row().w_full().pt(8.0).child(button)
}

/// A post the view is to go to that a stand-up draws outside the window: `true` for one under
/// the row, `false` for the summary, `None` for any other.
pub(super) fn apart(thread: &client::Thread, post: u64) -> Option<bool> {
    let standup = thread.standup.as_ref()?;
    if standup.summary.as_ref().is_some_and(|s| s.id == post) {
        return Some(false);
    }
    thread
        .posts
        .iter()
        .any(|p| p.id == post && p.folded)
        .then_some(true)
}

/// Where a stand-up's thread opens when no press named a post (D-1513-1): at its head while the
/// summary is unread or there is none. A read one opens at its newest post, as any thread does.
/// The window then starts at the first post, so what follows the head is the first reply and not
/// the start of the last window.
pub(super) fn open_at_head(t: &mut Thread, tx: &mut Tx) {
    let Read::Ready(thread) = &t.read else {
        return;
    };
    if let Some(standup) = &thread.standup
        && standup.summary.as_ref().is_none_or(|s| s.unread)
    {
        t.first = thread.posts.first().map(|p| p.id);
        tx.scroll_into_view(TOP);
    }
}

#[cfg(test)]
#[path = "standup_tests.rs"]
mod tests;
