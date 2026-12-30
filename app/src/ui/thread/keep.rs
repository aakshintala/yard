//! What a place keeps of the thread it had open (`places.rs`): the thread's home, and where its
//! posts were scrolled when the place was left, so going back shows it where it was (app.md, On
//! the Mac).

use rune::{ScrollPos, Tx};

use super::{Read, Thread, WINDOW, drawn};
use crate::ui::channel::Place;

/// The place the thread belongs to: its channel, the role of a Direct thread, or General. `None`
/// until it is read.
pub(in crate::ui) fn home(t: &Thread) -> Option<Place> {
    match &t.read {
        Read::Ready(thread) => Some(super::bar::place(t, thread).1),
        _ => None,
    }
}

/// Moves a thread left at its foot to the newest posts, when its window stopped short of them
/// (it was opened at a match): replies posted while the place was away are drawn (t-1741). One
/// scrolled up keeps its window.
pub(in crate::ui) fn to_newest(t: &mut Thread) {
    if !t.away
        && t.last.take().is_some()
        && let Read::Ready(thread) = &t.read
    {
        t.first = thread
            .posts
            .get(thread.posts.len().saturating_sub(WINDOW))
            .map(|p| p.id);
    }
}

/// Where the posts were scrolled up to when the owner had left the foot, read before the thread
/// is drawn again; `None` at the foot. Forgets the place it
/// was laid out at, so [`restore`] waits for the next layout.
pub(in crate::ui) fn rewind(t: &Thread) -> Option<f32> {
    let y = offset(t);
    t.scroll.set((ScrollPos::default(), 0));
    y
}

/// Where the posts are scrolled when the owner has left the foot; `None` at the foot.
pub(in crate::ui) fn offset(t: &Thread) -> Option<f32> {
    t.away.then_some(t.scroll.get().0.offset[1])
}

/// Scrolls the posts to `y`, or to the foot with none, once they are laid out with the read;
/// returns whether it did. The foot is asked for: every thread's posts share one scroll state,
/// so they are not there by themselves.
pub(in crate::ui) fn restore(t: &Thread, y: Option<f32>, tx: &mut Tx) -> bool {
    let laid = t.scroll.get().1;
    if laid == 0 || laid != drawn(t) {
        return false;
    }
    match y {
        Some(y) => tx.scroll_to_instant("thread-posts", 0.0, y),
        None => tx.scroll_to_bottom("thread-posts"),
    }
    true
}

/// Whether the owner has scrolled up from the foot.
#[cfg(test)]
pub(in crate::ui) fn is_away(t: &Thread) -> bool {
    t.away
}

#[cfg(test)]
mod tests {
    use super::super::{Unsure, unsure_key};

    /// D-943-1: a thread's unsure send saved by the old pin reads as `Unsure` after the move.
    #[test]
    fn old_unsure_send_reads() {
        let prefs = crate::prefs::tests::old_prefs("thread-unsure");
        let u = crate::prefs::get::<Unsure>(&prefs, &unsure_key("https://yard.example", 10))
            .expect("the kept send reads");
        assert_eq!(
            (u.draft.as_str(), u.words.as_str(), u.attached, u.at, u.send),
            ("Yes and more", "Yes", 1, 1765900001, 3)
        );
    }
}
