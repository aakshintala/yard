//! Inbox's "Mark all read", at the right of the Unread heading (app.md, Inbox rows; t-1521):
//! one write, `POST /api/seen?in=inbox`, with the newest post and the newest unread mark the
//! Inbox's read held. The rows
//! stay while it is out and go once the console takes it; a refusal leaves them, with its
//! words under the heading.

use rune::{El, col, el, row, text};
use rune_kit::{ButtonVariant, Kit};

use super::{Dismissing, heading, sync};
use crate::client::inbox::Unread;
use crate::client::picture::WriteError;
use crate::client::{Fetch, topics};
use crate::ui::home::{self, Home, Read};
use crate::ui::{Screen, State};

/// What the write marks read: posts up to `post`, and unread marks up to `mark`.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Through {
    post: u64,
    mark: u64,
}

/// The newest post any row of the Inbox's read holds, and the newest mark that read saw.
pub(in crate::ui) fn through(unread: &[Unread]) -> Option<Through> {
    let post = unread.iter().filter_map(|u| u.last_id).max()?;
    let mark = unread.iter().map(|u| u.mark).max().unwrap_or(0);
    Some(Through { post, mark })
}

/// The Unread heading. With rows listed, `through` is given and the control is at its right, at
/// least 44 points tall on the iPhone, and a refusal is under both.
pub(super) fn unread_heading(through: Option<Through>, d: &Dismissing, mac: bool, k: &Kit) -> El {
    let words = heading("Unread", "inbox-unread", k);
    let Some(through) = through else {
        return words;
    };
    let busy = d.writes.reading_all;
    let mut button = crate::ui::wrapping("Mark all read".into(), k, |b| {
        b.variant(ButtonVariant::Ghost)
            .disabled(busy)
            .on_press(move |st: &mut State| read_all(st, through))
    })
    .key("inbox-mark-all-read");
    if !mac {
        button = button.min_h(k.text_size(24.0).max(44.0));
    }
    // The heading's own padding goes, so its words and the control's share a middle.
    let top = row()
        .w_full()
        .flex_wrap()
        .center_y()
        .pt(if mac { 8.0 } else { 0.0 })
        .pr(8.0)
        .child(words.pt(0.0).pb(0.0))
        .child(el().grow(1.0))
        .child(button);
    col()
        .w_full()
        .child(top)
        .children(d.writes.read_all_line.as_ref().map(|line| {
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .px(16.0)
                .pb(4.0)
                .key("inbox-read-all-line")
        }))
}

pub(in crate::ui) fn recent_control(through: Option<Through>, d: &Dismissing, k: &Kit) -> El {
    let Some(through) = through else { return el() };
    col()
        .child(
            crate::ui::wrapping("Mark all read".into(), k, |b| {
                b.variant(ButtonVariant::Ghost)
                    .disabled(d.writes.reading_all)
                    .on_press(move |st: &mut State| read_all(st, through))
            })
            .min_h(44.0)
            .key("recent-mark-all-read"),
        )
        .children(d.writes.read_all_line.as_ref().map(|line| {
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
        }))
}

/// Sends the write, unless one is out. It and its answer are `State`'s, as a dismissal's are.
fn read_all(st: &mut State, through: Through) {
    if st.dismissals.reading_all {
        return;
    }
    st.dismissals.reading_all = true;
    st.dismissals.read_all_line = None;
    sync(st);
    send(st, through, false);
}

/// The write. A 401 `sign_in` opens the sign-in sheet, and a signed-in owner's write is sent
/// once more.
fn send(st: &mut State, through: Through, again: bool) {
    let Some(origin) = st.kept() else {
        return settled(st, through, Err(WriteError::NoAnswer));
    };
    let work =
        move |fetch: &dyn Fetch| topics::seen_inbox(fetch, &origin, through.post, through.mark);
    let started = crate::ui::run(st, work, move |st, answer, _| match answer {
        Err(WriteError::SignIn) if !again => {
            let then: crate::ui::signin::Again = Box::new(move |st, signed| match signed {
                true => send(st, through, true),
                false => settled(st, through, Err(WriteError::SignIn)),
            });
            crate::ui::signin::refused(st, then);
        }
        answer => settled(st, through, answer),
    });
    if !started {
        settled(st, through, Err(WriteError::NoAnswer));
    }
}

/// The console's answer: taken, the rows it marked go and Home reads again, which also drops
/// the answer of a read sent before the write.
fn settled(st: &mut State, through: Through, answer: Result<(), WriteError>) {
    st.dismissals.reading_all = false;
    match answer {
        Ok(()) => {
            // A read that landed while the write was out may hold a later post.
            let later = |u: &Unread| u.last_id.is_some_and(|id| id > through.post);
            for (_, s) in &mut st.screens {
                let held = match s {
                    Screen::Needs(n) => n.unread.as_mut(),
                    Screen::Home(Home {
                        read: Read::Ready(lists),
                        ..
                    }) => lists.unread.as_mut(),
                    _ => None,
                };
                if let Some(rows) = held {
                    rows.retain(later);
                }
            }
            super::super::recent::sync_inbox(st);
            home::refresh(st);
        }
        Err(e) => st.dismissals.read_all_line = Some(e.line()),
    }
    sync(st);
}

#[cfg(test)]
#[path = "read_all_tests.rs"]
mod tests;
