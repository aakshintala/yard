//! A post's own link (app.md, Links in a post): a thread opened at a post by its `#<n>`,
//! scrolled to it and marked for 2 seconds. Copy link, in the post's menu (`post_actions`), copies
//! `#<post id>`.

use rune::{El, Tx};
use rune_kit::Kit;

use super::{Read, Thread};
use crate::ui::{Screen, State};

/// Seconds a post opened by its `#<n>` stays marked.
pub(super) const LIT: f64 = 2.0;

/// Opens thread `id` at `post`: the thread drawn on top goes there at once, any other opens.
pub(crate) fn open_at(st: &mut State, origin: String, id: u64, title: String, post: u64) {
    super::open_with(st, origin, id, title, None, Some(post));
}

/// After a read lands: the post asked for, when the thread holds it, put in the window and marked
/// until [`LIT`] seconds after `now`. Returns it, for the view to go to.
pub(super) fn arrive(t: &mut Thread, now: f64, tx: &mut Tx) -> Option<u64> {
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    let post = t.goto.take()?;
    if !thread.posts.iter().any(|p| p.id == post) {
        return None;
    }
    super::show(t, post);
    t.lit = Some((post, now + LIT));
    tx.wake_at(now + LIT);
    Some(post)
}

/// Runs each frame: a mark whose 2 seconds are up goes.
pub(in crate::ui) fn fade(st: &mut State, now: f64) -> bool {
    let mut changed = false;
    for (_, s) in st.conversation_screens_mut() {
        if let Screen::Thread(t) = s
            && t.lit.is_some_and(|(_, until)| now >= until)
        {
            t.lit = None;
            changed = true;
        }
    }
    changed
}

/// A post's row: tinted while it is marked. Its menu is `post_actions`'.
pub(super) fn dress(t: &Thread, id: u64, row: El, k: &Kit) -> El {
    match t.lit {
        Some((p, _)) if p == id => row.fill(k.c.bg_accent.alpha(0.18)),
        _ => row,
    }
}

#[cfg(test)]
#[path = "post_link_tests.rs"]
mod tests;
