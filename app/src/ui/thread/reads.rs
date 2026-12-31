//! Reading and refreshing an open thread.

use super::*;

/// Reads the thread again. What is drawn stays until the answer lands.
pub(crate) fn refresh(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    t.seq += 1;
    t.reading = true;
    if let Some(u) = t.unsure.as_mut().filter(|u| u.check != Check::Missing) {
        u.read = Some(t.seq);
    }
    edit::reading(t);
    let (uid, seq, origin) = (t.uid, t.seq, t.origin.clone());
    let words = t
        .find
        .as_ref()
        .map(|f| f.words.clone())
        .filter(|w| !w.is_empty());
    let comment = t.comment.clone();
    let work = move |fetch: &dyn crate::client::Fetch| match (comment, words) {
        (Some(comment), _) => comments::read(fetch, &origin, id, &comment),
        (_, Some(words)) => client::find(fetch, &origin, id, &words),
        (_, None) => client::get(fetch, &origin, id),
    };
    let written = menu::written(st, id);
    let started = super::super::run(st, work, move |st, answer, tx| {
        landed(st, id, (uid, seq), answer.ok(), written, tx);
    });
    read_nav(st, id);
    if !started {
        landed(st, id, (uid, seq), None, written, &mut Tx::default());
    }
}

/// A thread with no nav reads it itself, at each refresh: the `@` list needs its roles even when
/// Home never read one. A read that fails is said, and made again at the next refresh (t-1155).
pub(super) fn read_nav(st: &mut State, id: u64) {
    let Some(t) = find(st, id).filter(|t| t.nav.is_none()) else {
        return;
    };
    let (uid, origin) = (t.uid, t.origin.clone());
    super::super::run(
        st,
        move |fetch: &dyn crate::client::Fetch| match crate::client::nav::get(fetch, &origin) {
            Ok(nav) => Ok(nav),
            // No nav: the console's role list still names the roles.
            Err(e) => Err((
                e,
                crate::client::roles::names(fetch, &origin).unwrap_or_default(),
            )),
        },
        move |st, answer, _| {
            let Some(t) = find_uid(st, id, uid).filter(|t| t.nav.is_none()) else {
                return;
            };
            match answer {
                Ok(nav) => t.nav = Some(nav),
                Err((e, names)) => {
                    eprintln!("yard-app: the nav of thread {id} failed to read: {e:?}");
                    if !names.is_empty() {
                        t.roster = names;
                    }
                }
            }
        },
    );
}

/// The answer to read `seq` of screen `uid`, or `None` for none, asked when the owner's follow
/// writes for the thread were `written` in number. A failed read after one that landed keeps what
/// is drawn.
pub(super) fn landed(
    st: &mut State,
    id: u64,
    (uid, seq): (u64, u64),
    answer: Option<client::Thread>,
    written: u64,
    tx: &mut Tx,
) {
    let now = st.clock;
    // A follow the owner wrote while this read was in flight is newer than what the read says.
    let answer = match answer {
        Some(mut th) if menu::written(st, id) != written => {
            menu::as_written(st, id, &mut th);
            Some(th)
        }
        other => other,
    };
    #[cfg(test)]
    {
        st.thread_answers += 1;
    }
    let find_origin = find_uid(st, id, uid).map(|t| t.origin.clone());
    let writing: std::collections::HashMap<u64, String> = st
        .card_writes
        .iter()
        .filter(|((origin, thread, _), _)| *thread == id && find_origin.as_ref() == Some(origin))
        .map(|((_, _, post), note)| (*post, note.clone()))
        .collect();
    let Some(t) = find_uid(st, id, uid).filter(|t| t.seq == seq) else {
        return;
    };
    t.reading = false;
    t.pull_busy = false;
    let mut sent = false;
    if let Some(u) = t.unsure.as_mut().filter(|u| u.read == Some(seq)) {
        u.read = None;
        u.check = match &answer {
            None => Check::Failed,
            Some(th) if th.posts.iter().any(|p| u.sent(p)) => {
                sent = true;
                Check::Reading
            }
            Some(_) => Check::Missing,
        };
    }
    // A read that failed leaves the old posts on the screen, which say nothing of a Save.
    let landed_read = answer.is_some();
    let opening = !matches!(&t.read, Read::Ready(r) if t.comment.is_none() || r.id != t.id);
    if opening && let Some(th) = &answer {
        t.opening_mark = th.mark;
    }
    // An answer for words the find bar's field no longer holds sets no marks and no state
    // (D-1516-1); the posts it brings still land.
    let find_current = t.find.as_ref().is_some_and(finder::asks_field);
    if let Some(f) = t.find.as_mut().filter(|_| find_current) {
        finder::answered(f, landed_read);
    }
    let (first, answered) = match answer {
        Some(thread) => {
            let (first, answered) = land(t, thread, find_current, &writing);
            (first.or_else(|| post_link::arrive(t, now, tx)), answered)
        }
        None if matches!(t.read, Read::Ready(_)) => (None, Vec::new()),
        None => {
            t.read = Read::Failed;
            (None, Vec::new())
        }
    };
    match first {
        Some(post) => tx.scroll_into_view(format!("post-{post}")),
        None if opening => standup::open_at_head(t, tx),
        None => {}
    }
    let origin = t.origin.clone();
    if sent && let Some(u) = t.unsure.take() {
        send::settle_picks(st, id, &u.picks);
        taken(st, id, &u.draft, &u.files, tx);
    }
    // An option answer that got no reply is shown taken: its note and files are done with.
    for sent in answered {
        taken(st, id, &sent.draft, &sent.files, tx);
    }
    keep_unsure_answers(st, id);
    keep_notes(st, id);
    // A send still on its way stays kept even when a read did not find it: it may land yet.
    if find(st, id).is_some_and(|t| t.unsure.is_none() || (!t.checking() && !t.sending)) {
        st.unset(&unsure_key(&origin, id));
    }
    mark_seen(st, id);
    if landed_read {
        edit::read_back(st, id, seq);
        pages::landed(st);
    }
    edit_chosen(st, id, tx);
}

/// Edit on a channel entry's root or a Direct message, whose thread `id` was just opened: the
/// edit begins once the thread is read, at once when it is.
pub(in crate::ui) fn edit_when_read(st: &mut State, id: u64, post: u64, tx: &mut Tx) {
    if let Some(t) = find(st, id) {
        t.edit_next = Some(post);
    }
    focus_reply(st, tx);
    edit_chosen(st, id, tx);
}

/// Begins the edit chosen on a channel entry or a Direct message, once its thread is read and
/// still on top.
pub(super) fn edit_chosen(st: &mut State, id: u64, tx: &mut Tx) {
    if !matches!(st.conversation_top(), Screen::Thread(t) if t.id == id && matches!(t.read, Read::Ready(_)))
    {
        return;
    }
    if let Some(post) = find(st, id).and_then(|t| t.edit_next.take()) {
        edit::begin(st, id, post, tx);
    }
}

/// A read that landed: the posts are replaced, and the window and the place kept (D-299-1).
/// Returns the first match when the thread opened from search has yet to go to it, and what the
/// option answers it shows taken had sent besides their option. The find bar takes the marks only
/// when `find_current`: its field holds the words the read searched.
pub(super) fn land(
    t: &mut Thread,
    thread: client::Thread,
    find_current: bool,
    writing: &std::collections::HashMap<u64, String>,
) -> (Option<u64>, Vec<cards::Submitted>) {
    let posts = &thread.posts;
    if t.first.is_none() {
        t.first = posts.get(posts.len().saturating_sub(WINDOW)).map(|p| p.id);
    }
    let newest = posts.last().map_or(0, |p| p.id);
    if t.comment.is_none() && (!t.away || t.seen == 0) {
        t.seen = newest;
    }
    let mut first = None;
    if let Some(f) = t.find.as_mut().filter(|_| find_current) {
        f.matches = thread.matches.clone();
        f.at = f.at.min(f.matches.len().saturating_sub(1));
        if !f.placed
            && let Some(&post) = f.matches.first()
        {
            f.placed = true;
            first = Some(post);
        }
    }
    t.title = thread.title.clone();
    t.cards.start(&thread);
    let answered = t.cards.settle(&thread, writing);
    if let Some(role) = thread.direct_role() {
        mention::direct_read(t, role);
    }
    t.more.retain(|id| {
        !thread
            .posts
            .iter()
            .any(|p| p.id == *id && cut(&p.text).is_none())
    });
    t.read = Read::Ready(Box::new(thread));
    if let Some(post) = first {
        show(t, post);
    }
    (first, answered)
}

/// Moves the window to hold `post`, which the view then goes to, and opens it whole: a match
/// past the fold of a long post is drawn and marked. A post outside the window starts a new
/// one, [`WINDOW`] posts from it, so a match early in a long thread never draws every post
/// since; the posts after it are read with "Newer posts" and "Newest". In a stand-up, a post
/// under "What the roles wrote" opens the row instead.
pub(super) fn show(t: &mut Thread, post: u64) {
    let Read::Ready(thread) = &t.read else {
        t.more.insert(post);
        return;
    };
    if thread
        .posts
        .iter()
        .any(|p| p.id == post && cut(&p.text).is_some())
    {
        t.more.insert(post);
    }
    if let Some(folded) = standup::apart(thread, post) {
        t.roles_open |= folded;
        return;
    }
    let posts = &thread.posts;
    let Some(at) = posts.iter().position(|p| p.id == post) else {
        return;
    };
    let (from, to) = bounds(t.first, t.last, posts);
    if at < from || at >= to {
        let end = at + WINDOW;
        t.first = Some(post);
        t.last = (end < posts.len()).then(|| posts[end - 1].id);
    }
}

/// The window's first and one past its last post, as places in `posts`.
pub(super) fn bounds(first: Option<u64>, last: Option<u64>, posts: &[Post]) -> (usize, usize) {
    let from = first
        .and_then(|f| posts.iter().position(|p| p.id >= f))
        .unwrap_or(0);
    let to = last
        .and_then(|l| posts.iter().rposition(|p| p.id <= l))
        .map_or(posts.len(), |i| i + 1);
    (from, to.max(from))
}

/// Whether the title holds every word of the search, as a hit on the title alone does. A title
/// that holds only some of the words, with the rest in the posts, is not one.
pub(super) fn title_hit(t: &Thread) -> bool {
    t.find.as_ref().is_some_and(|f| {
        let words = words(&f.words);
        !words.is_empty()
            && words
                .iter()
                .all(|w| !super::super::search::matched(&t.title, &[w]).is_empty())
    })
}

/// Reads the thread on top again every [`EVERY`] seconds, unless its last read has not landed. A
/// thread another screen covers is not read (console-api.md, Refresh).
pub(in crate::ui) fn tick(st: &mut State) -> bool {
    let id = match st.conversation_top() {
        Screen::Thread(t) if !t.reading => t.id,
        _ => return false,
    };
    refresh(st, id);
    true
}

/// The thread on top was kept for a place gone back to, or carried to one: it reads at once,
/// with a read out or not, and its schedule starts from now (console-api.md, Refresh).
pub(in crate::ui) fn reread(st: &mut State) {
    let Screen::Thread(t) = st.conversation_top_mut() else {
        return;
    };
    t.covered = false;
    let id = t.id;
    refresh(st, id);
    st.thread_due = None;
}

/// Runs each frame: marks each thread under another screen as covered, and reads a covered
/// thread at once when it is on top again, since it read nothing while covered. Returns whether
/// a read started.
pub(in crate::ui) fn uncover(st: &mut State) -> bool {
    let top = *st.nav.top();
    for (i, screen) in st.conversation_screens_mut() {
        if let Screen::Thread(t) = screen
            && *i != top
        {
            t.covered = true;
        }
    }
    let id = match st.conversation_top_mut() {
        Screen::Thread(t) if t.covered => {
            if t.reading {
                // A read out may predate the cover: stay covered, so the next frame after it
                // lands reads again.
                return false;
            }
            t.covered = false;
            t.id
        }
        _ => return false,
    };
    refresh(st, id);
    true
}
