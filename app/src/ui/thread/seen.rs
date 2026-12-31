//! The visible post window and read markers of a thread.

use super::*;

/// The posts in the window.
pub(super) fn window<'a>(t: &Thread, posts: &'a [Post]) -> &'a [Post] {
    let (from, to) = bounds(t.first, t.last, posts);
    &posts[from..to]
}

/// What the posts' viewport holds, as a number: it changes with the window and when the read
/// lands, so a place reported for older content is told from one for this.
pub(super) fn drawn(t: &Thread) -> u64 {
    match &t.read {
        Read::Ready(thread) => {
            let (from, to) = bounds(t.first, t.last, &thread.posts);
            // The window moving to other posts of the same count is another content.
            ((from as u64) << 32) | ((to - from) as u64 + 1)
        }
        _ => 0,
    }
}

/// The last laid-out position of the visible thread, for opt-in measurement.
#[cfg(target_os = "macos")]
pub(in crate::ui) fn measure_position(st: &State) -> Option<ScrollPos> {
    let Screen::Thread(t) = st.conversation_top() else {
        return None;
    };
    if !matches!(t.read, Read::Ready(_)) {
        return None;
    }
    let (pos, laid) = t.scroll.get();
    (laid != 0 && laid == drawn(t)).then_some(pos)
}

/// Reveal all already-read posts before the opt-in scroll measurement starts.
#[cfg(target_os = "macos")]
pub(in crate::ui) fn measure_reveal_all(st: &mut State) -> bool {
    let Screen::Thread(t) = st.conversation_top_mut() else {
        return false;
    };
    let Read::Ready(thread) = &t.read else {
        return false;
    };
    let Some(first) = thread.posts.first().map(|post| post.id) else {
        return false;
    };
    if bounds(t.first, t.last, &thread.posts).0 == 0 {
        return false;
    }
    t.first = Some(first);
    true
}

/// Runs each frame: when the thread drawn is scrolled to its top and older posts are left,
/// shows the next [`WINDOW`] above and keeps the post that was at the top where it is. A
/// stand-up's head is above its window, so there every older post shows, under the head, and the
/// head is what keeps its place.
pub(in crate::ui) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Screen::Thread(t) = st.conversation_top_mut() else {
        return false;
    };
    let Read::Ready(thread) = &t.read else {
        return false;
    };
    let (at, laid) = t.scroll.get();
    // The place reported is of the content drawn now, not of what the posts replaced.
    if laid != drawn(t) {
        return false;
    }
    if at.offset[1] > 1.0 {
        t.armed = true;
        return false;
    }
    // With no overflow the view is at the top and nothing can move it, so it never re-arms.
    if !t.armed && at.max[1] > 0.0 {
        return false;
    }
    let (from, _) = bounds(t.first, t.last, &thread.posts);
    if from == 0 {
        return false;
    }
    let (first, kept) = match &thread.standup {
        Some(_) => (0, standup::TOP.to_owned()),
        None => (
            from.saturating_sub(WINDOW),
            format!("post-{}", thread.posts[from].id),
        ),
    };
    t.first = Some(thread.posts[first].id);
    t.armed = false;
    tx.keep_on_screen(kept);
    true
}

pub(super) fn away(st: &mut State, id: u64, far: bool) {
    let Some(uid) = find(st, id).map(|t| t.uid) else {
        return;
    };
    if super::super::places::restoring(st, uid) {
        return;
    }
    let Some(t) = find(st, id) else {
        return;
    };
    t.away = far;
    if !far && let Read::Ready(thread) = &t.read {
        t.seen = thread.posts.last().map_or(0, |p| p.id);
    }
    mark_seen(st, id);
}

/// Tells `yardd` the newest post the owner has seen, when it has not been told. One tell is out
/// at a time; a failed one is made again with the next read. The first one is the opening, and
/// carries the read's `mark`; a post read on screen after it sends 0, which clears no mark.
pub(super) fn mark_seen(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    if t.left || t.marking.is_some() || t.seen <= t.marked {
        return;
    }
    let (uid, post, origin) = (t.uid, t.seen, t.origin.clone());
    let mark = if t.marked == 0 { t.opening_mark } else { 0 };
    t.marking = Some(post);
    let wire = match &t.read {
        Read::Ready(r) => r.id,
        _ => id,
    };
    let version = st.last.recent_unread_version(&origin, wire);
    let from = origin.clone();
    let work = move |fetch: &dyn crate::client::Fetch| client::seen(fetch, &from, wire, post, mark);
    let started = super::super::run(st, work, move |st, answer, _| {
        if answer.is_ok() && st.last.recent_unread_version(&origin, wire) == version {
            super::super::recent::written(st, &origin, wire, Some((post, mark != 0)));
        }
        let open = find_uid(st, id, uid).is_some();
        let t = if open {
            find_uid(st, id, uid)
        } else {
            super::super::places::kept_thread(st, id, uid)
        };
        let Some(t) = t else { return };
        t.marking = None;
        if answer.is_ok() {
            t.marked = t.marked.max(post);
            if open {
                mark_seen(st, id);
            }
        }
    });
    if !started && let Some(t) = find(st, id) {
        t.marking = None;
    }
}

pub(super) fn newest(st: &mut State, id: u64, tx: &mut Tx) {
    if let Some(t) = find(st, id)
        && t.last.take().is_some()
        && let Read::Ready(thread) = &t.read
    {
        // The window stopped short of the newest: it is the newest posts again.
        t.first = thread
            .posts
            .get(thread.posts.len().saturating_sub(WINDOW))
            .map(|p| p.id);
    }
    away(st, id, false);
    tx.scroll_to_bottom("thread-posts");
}
