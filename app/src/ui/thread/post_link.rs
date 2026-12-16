//! A post's own link (app.md, Links in a post): a thread opened at a post by its `#<n>`,
//! scrolled to it and marked for 2 seconds, and Copy link, which copies `#<post id>` from the
//! post's menu: a right-click on the Mac, a long press on iPhone.

use rune::{El, PointerKind, PointerPress, Tx};
use rune_kit::{Kit, Menu, MenuItem};

use super::{Read, Thread};
use crate::ui::{Screen, State};

/// Seconds a post opened by its `#<n>` stays marked.
pub(super) const LIT: f64 = 2.0;

/// Opens thread `id` at `post`: the thread drawn on top goes there at once, any other opens.
pub fn open_at(st: &mut State, origin: String, id: u64, title: String, post: u64, tx: &mut Tx) {
    super::open_with(st, origin, id, title, None, Some(post), tx);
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
    for (_, s) in &mut st.screens {
        if let Screen::Thread(t) = s
            && t.lit.is_some_and(|(_, until)| now >= until)
        {
            t.lit = None;
            changed = true;
        }
    }
    changed
}

/// A post's row: tinted while it is marked, and opening its menu.
pub(super) fn dress(t: &Thread, id: u64, row: El, k: &Kit) -> El {
    let row = match t.lit {
        Some((p, _)) if p == id => row.fill(k.c.bg_accent.alpha(0.18)),
        _ => row,
    };
    row.on_secondary_press(move |st: &mut State, at: PointerPress, _: &mut Tx| {
        st.post_menu = Some((id, at));
    })
    .on_long_press(move |st: &mut State, at: rune::PointerEvent, _: &mut Tx| {
        st.post_menu = Some((id, at.window()));
    })
    // A long press is iPhone's; a mouse held down on the Mac selects text.
    .long_press_pointer_kinds([PointerKind::Touch])
}

/// The post's menu, over the thread: Copy link.
pub(in crate::ui) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some((id, at)) = st.post_menu else {
        return;
    };
    Menu::new("post-menu")
        .open(true)
        .at(at.x, at.y)
        .on_close(|st: &mut State| st.post_menu = None)
        .item(
            MenuItem::new("Copy link")
                .key("post-copy-link")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| {
                    st.post_menu = None;
                    tx.copy(format!("#{id}"));
                }),
        )
        .build_overlay(k, layer);
}

#[cfg(test)]
#[path = "post_link_tests.rs"]
mod tests;
