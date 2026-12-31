//! Reading and reconciling Recent and inbox data.

use super::*;

/// Unread's rows, newest post first, and whether each needs the owner.
pub(super) fn unread_rows(r: &Recent) -> Vec<(Unread, bool)> {
    let mut rows: Vec<(Unread, bool)> = Vec::new();
    let needs = r.needs_threads.iter().filter(|u| !u.read);
    for (u, needs) in needs
        .map(|u| (u, true))
        .chain(r.unread.iter().flatten().map(|u| (u, false)))
    {
        if !rows.iter().any(|(row, _)| row.id == u.id) {
            rows.push((u.clone(), needs));
        }
    }
    rows.sort_by_key(|a| std::cmp::Reverse((a.0.last_at, a.0.last_id)));
    rows
}

/// Drops what is read from Unread. A thread that needs the owner keeps its row, marked read.
pub(super) fn mark_read(r: &mut Recent, read: impl Fn(&Unread) -> bool) {
    if let Some(rows) = &mut r.unread {
        rows.retain(|row| !read(row));
    }
    for row in &mut r.needs_threads {
        if read(row) {
            row.read = true;
        }
    }
}

pub(super) fn apply_overrides(r: &mut Recent) {
    let overrides = std::mem::take(&mut r.inbox_overrides);
    mark_read(r, |row| {
        overrides
            .get(&row.id)
            .is_some_and(|(_, post)| row.last_id.is_some_and(|last| last <= *post))
    });
    r.inbox_overrides = overrides;
}

/// A seen write of `id` up to `post`.
pub(super) fn seen(r: &mut Recent, id: u64, post: u64, clear_mark: bool) {
    let marked = !clear_mark
        && r.page
            .as_ref()
            .and_then(|p| p.topics.iter().find(|x| x.thread.id == id))
            .is_some_and(|x| x.marked);
    if !marked {
        mark_read(r, |row| {
            row.id == id && row.last_id.is_some_and(|last| last <= post)
        });
    }
}

/// `id` was marked unread.
pub(super) fn unseen(r: &mut Recent, id: u64) {
    if let Some(row) = r.needs_threads.iter_mut().find(|u| u.id == id) {
        row.read = false;
    } else if let Some(row) = r
        .page
        .as_ref()
        .and_then(|p| p.topics.iter().find(|row| row.thread.id == id))
        && let Some(unread) = &mut r.unread
        && !unread.iter().any(|u| u.id == id)
    {
        unread.push(row.thread.clone());
    }
}

/// Apply writes made after a read began without hiding posts newer than the seen post.
pub(super) fn reconcile(page: &mut recent::Recent, changes: &[(u64, Option<(u64, bool)>)]) {
    for row in &mut page.topics {
        if let Some((_, change)) = changes.iter().find(|(id, _)| *id == row.thread.id) {
            match change {
                None => {
                    row.unread = true;
                    row.marked = true;
                }
                Some((post, clear_mark))
                    if row.thread.last_id.is_some_and(|last| last <= *post) =>
                {
                    if *clear_mark {
                        row.marked = false;
                    }
                    row.unread = row.marked;
                }
                _ => {}
            }
        }
    }
}

/// Whether a copy of thread `id` already holds a post later than `post`.
pub(super) fn newer(st: &State, origin: &str, id: u64, post: u64) -> bool {
    st.screens.iter().any(|(_, screen)| {
        matches!(screen, Screen::Recent(r) if r.origin == origin &&
            [&r.page, &r.pending].into_iter().flatten().any(|page|
                page.topics.iter().any(|row| row.thread.id == id && row.thread.last_id.is_some_and(|last| last > post))))
    })
}

/// A successful write changes every copy, even when the screen that sent it has been left.
pub(crate) fn written(st: &mut State, origin: &str, id: u64, change: Option<(u64, bool)>) {
    // A scrolled page keeps its old preview, while its pending replacement can already know of
    // a newer post. Do not let a tell of the old preview clear that newer unread state.
    let newer = change.is_some_and(|(post, _)| newer(st, origin, id, post));
    st.last.recent_write(origin, id, change);
    if !newer {
        copies(st, origin, id, change, true);
    }
}

/// Changes each page and the kept copy by its own row, and with `lists` Unread's rows too.
pub(super) fn copies(
    st: &mut State,
    origin: &str,
    id: u64,
    change: Option<(u64, bool)>,
    lists: bool,
) {
    let changes = [(id, change)];
    if let Some(mut page) = st.last.recent(origin) {
        reconcile(&mut page, &changes);
        st.last.keep_recent(origin, &page);
    }
    for (_, screen) in &mut st.screens {
        if let Screen::Recent(r) = screen
            && r.origin == origin
        {
            if change.is_none() {
                r.inbox_overrides.remove(&id);
            }
            for page in [&mut r.page, &mut r.pending].into_iter().flatten() {
                reconcile(page, &changes);
            }
            match change {
                Some((post, clear_mark)) if lists => seen(r, id, post, clear_mark),
                Some(_) => {}
                None => unseen(r, id),
            }
        }
    }
}

/// A taken "Mark all read" up to `post`: each copy of All's rows it covered is read. A thread
/// that needs the owner is not touched. The write does not say which unread marks it cleared, so
/// a marked row stays until the next read.
pub(crate) fn all_read(st: &mut State, origin: &str, post: u64) {
    let kept = st.last.recent(origin);
    let mut pages: Vec<&recent::Recent> = kept.iter().collect();
    let mut needs = Vec::new();
    for (_, screen) in &st.screens {
        if let Screen::Recent(r) = screen
            && r.origin == origin
        {
            pages.extend([&r.page, &r.pending].into_iter().flatten());
            needs.extend(r.needs_threads.iter().map(|u| u.id));
        }
    }
    let rows = || pages.iter().flat_map(|page| &page.topics);
    needs.extend(
        rows()
            .filter(|row| row.owes.iter().any(|o| o == "owner"))
            .map(|row| row.thread.id),
    );
    let covered: std::collections::BTreeSet<u64> = rows()
        .filter(|row| row.unread && row.thread.last_id.is_some_and(|last| last <= post))
        .map(|row| row.thread.id)
        .filter(|id| !needs.contains(id))
        .collect();
    for id in covered {
        let change = Some((post, false));
        let lists = !newer(st, origin, id, post);
        st.last.recent_write(origin, id, change);
        copies(st, origin, id, change, lists);
    }
}

pub(super) fn refresh_unread_rows(r: &mut Recent, page: &recent::Recent, generation: u64) {
    // Recent's page and Home's unread list are separate reads. Only remove an existing row
    // when this page is at least as new as that row; do not introduce or reorder rows here.
    for unread in r.unread.iter().flatten().chain(r.needs_threads.iter()) {
        if let Some(row) = page.topics.iter().find(|row| {
            row.thread.id == unread.id && !row.unread &&
                matches!((row.thread.last_id, unread.last_id), (Some(fresh), Some(old)) if fresh >= old)
        }) && let Some(post) = row.thread.last_id {
            r.inbox_overrides.insert(unread.id, (generation, post));
        }
    }
    apply_overrides(r);
}

pub(super) fn load(st: &mut State, uid: u64, before: Option<u64>) {
    load_as(st, uid, before, false);
}

pub(super) fn load_as(st: &mut State, uid: u64, before: Option<u64>, pull: bool) {
    let serial = st.last.recent_serial();
    let inbox_generation = st.last.recent_inbox_landed();
    let Some(r) = find(st, uid) else { return };
    if (r.busy && !pull) || (pull && r.pulling) {
        return;
    }
    r.busy = true;
    r.pulling = pull;
    r.load_number += 1;
    r.read_serial = serial;
    r.read_inbox_generation = inbox_generation;
    let number = r.load_number;
    let origin = r.origin.clone();
    let from = origin.clone();
    let started = crate::ui::run(
        st,
        move |f| {
            (
                recent::get(f, &from, before),
                crate::client::nav::get(f, &from).ok(),
            )
        },
        move |st, (answer, nav), _| land(st, uid, number, before, answer, nav),
    );
    if !started {
        land(
            st,
            uid,
            number,
            before,
            Err(RecentError::Read(crate::client::ReadError::NoAnswer)),
            None,
        );
    }
}

pub(super) fn land(
    st: &mut State,
    uid: u64,
    number: u64,
    before: Option<u64>,
    answer: Result<recent::Recent, RecentError>,
    nav: Option<Nav>,
) {
    let Some((origin, serial)) = find(st, uid).map(|r| (r.origin.clone(), r.read_serial)) else {
        return;
    };
    let changes = st.last.recent_changes(&origin, serial);
    let inbox_landed = st.last.recent_inbox_landed();
    let Some(r) = find(st, uid) else { return };
    if r.load_number != number {
        return;
    }
    r.busy = false;
    r.pulling = false;
    if nav.is_some() {
        r.nav = nav;
    }
    match answer {
        Ok(mut page) => {
            reconcile(&mut page, &changes);
            if inbox_landed <= r.read_inbox_generation {
                refresh_unread_rows(r, &page, r.read_inbox_generation);
            }
            r.error = None;
            if let Some(old) = &r.page {
                if before.is_some() {
                    let mut joined = old.topics.clone();
                    for row in page.topics {
                        if !joined.iter().any(|x| x.thread.id == row.thread.id) {
                            joined.push(row);
                        }
                    }
                    page.topics = joined;
                } else if old.topics.len() > 30 {
                    let first_ids: Vec<_> = page.topics.iter().map(|x| x.thread.id).collect();
                    page.topics.extend(
                        old.topics
                            .iter()
                            .filter(|x| !first_ids.contains(&x.thread.id))
                            .cloned(),
                    );
                    page.next_before = old.next_before;
                }
            }
            if before.is_none() && r.offset.get() > 1.0 && r.page.is_some() {
                if let Some(old) = &mut r.page {
                    for row in &mut old.topics {
                        if let Some(fresh) = page
                            .topics
                            .iter()
                            .find(|fresh| fresh.thread.id == row.thread.id)
                        {
                            row.unread = fresh.unread;
                            row.marked = fresh.marked;
                        }
                    }
                }
                r.pending = Some(page);
                let kept = r.page.clone();
                let origin = r.origin.clone();
                if let Some(kept) = kept {
                    st.last.keep_recent(&origin, &kept);
                }
                return;
            }
            r.pending = None;
            r.page = Some(page.clone());
            let origin = r.origin.clone();
            st.last.keep_recent(&origin, &page);
        }
        Err(error) => {
            if r.page.is_none() {
                r.error = Some(error);
            }
        }
    }
}

pub(crate) fn tick(st: &mut State) -> bool {
    let uid = match crate::ui::layout::main_screen(st) {
        Screen::Recent(r) => r.uid,
        _ => return false,
    };
    load(st, uid, None);
    true
}

pub(crate) fn pulled(st: &mut State) -> bool {
    let shown = match crate::ui::layout::main_screen(st) {
        Screen::Recent(r) => Some(r.uid),
        _ => None,
    };
    let open = st.nav.entries().to_vec();
    let mut returning = None;
    for (id, screen) in &mut st.screens {
        if open.contains(id)
            && let Screen::Recent(r) = screen
        {
            let visible = shown == Some(r.uid);
            if visible && !r.visible {
                returning = Some(r.uid);
            }
            r.visible = visible;
        }
    }
    if let Some(uid) = returning {
        load(st, uid, None);
    }
    let Some(uid) = shown else { return false };
    let Some(r) = find(st, uid) else { return false };
    let pull = crate::ui::pull::pulled(r.offset.get(), &mut r.armed);
    let pending = if r.offset.get() <= 1.0 {
        r.pending.take()
    } else {
        None
    };
    let changed = pending.is_some();
    if let Some(page) = pending {
        r.page = Some(page.clone());
        let origin = r.origin.clone();
        st.last.keep_recent(&origin, &page);
    }
    if pull {
        home::pull_inbox_read(st);
        load_as(st, uid, None, true);
    }
    pull || changed
}
