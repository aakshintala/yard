//! Recent: the owner's followed threads, in the server's latest-activity order.

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, col, el, row, text};
use rune_kit::{Button, Kit, Spinner};

use super::{Device, Screen, State, card, home, needs};
use crate::client::inbox::Unread;
use crate::client::{
    nav::Nav,
    recent::{self, RecentError},
};

pub struct Recent {
    uid: u64,
    origin: String,
    page: Option<recent::Recent>,
    pending: Option<recent::Recent>,
    nav: Option<Nav>,
    error: Option<RecentError>,
    busy: bool,
    load_number: u64,
    read_serial: u64,
    read_inbox_generation: u64,
    /// Read rows suppressed until a later Home inbox read arrives, keyed by thread.
    inbox_overrides: std::collections::HashMap<u64, (u64, u64)>,
    pulling: bool,
    offset: Rc<Cell<f32>>,
    armed: bool,
    visible: bool,
    filter_unread: bool,
    unread: Option<Vec<Unread>>,
    unread_needs: Vec<Unread>,
    unread_pending: bool,
    pub(super) dismiss: needs::Dismissing,
}

fn find(st: &mut State, uid: u64) -> Option<&mut Recent> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Recent(r) if r.uid == uid => Some(r),
        _ => None,
    })
}

#[cfg(test)]
pub(crate) fn loaded(st: &State) -> bool {
    matches!(st.top(), Screen::Recent(r) if r.page.is_some())
}

pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    st.opened += 1;
    let uid = st.opened;
    let page = st.last.recent(&origin);
    let nav = home::nav_now(st).cloned();
    super::open_place(
        st,
        Screen::Recent(Recent {
            uid,
            origin,
            page,
            pending: None,
            nav,
            error: None,
            busy: false,
            load_number: 0,
            read_serial: 0,
            read_inbox_generation: 0,
            inbox_overrides: Default::default(),
            pulling: false,
            offset: Rc::default(),
            armed: true,
            visible: true,
            filter_unread: false,
            unread: None,
            unread_needs: Vec::new(),
            unread_pending: true,
            dismiss: needs::Dismissing::default(),
        }),
    );
    sync_inbox(st);
    needs::sync(st);
    load(st, uid, None);
}

/// Mirror Home's combined Inbox read independently of the Recent endpoint.
pub(super) fn sync_inbox(st: &mut State) {
    let snapshot = st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(h) => Some((
            match &h.read {
                home::Read::Ready(l) => Some((l.unread.clone(), l.unread_needs.clone())),
                _ => None,
            },
            h.unread_pending,
        )),
        _ => None,
    });
    let Some((lists, pending)) = snapshot else {
        return;
    };
    let since = st.last.recent_inbox_serial();
    let inbox_landed = st.last.recent_inbox_landed();
    for (_, screen) in &mut st.screens {
        if let Screen::Recent(r) = screen {
            r.unread_pending = pending;
            if let Some((unread, needs)) = &lists {
                r.unread = unread.clone();
                r.unread_needs = needs.clone().unwrap_or_default();
                r.inbox_overrides
                    .retain(|_, (generation, _)| *generation >= inbox_landed);
                let keep = |row: &Unread| {
                    !r.inbox_overrides
                        .get(&row.id)
                        .is_some_and(|(_, post)| row.last_id.is_some_and(|last| last <= *post))
                };
                if let Some(rows) = &mut r.unread {
                    rows.retain(&keep);
                }
                r.unread_needs.retain(keep);
                for (id, change) in st.last.recent_changes(&r.origin, since) {
                    match change {
                        Some((post, clear_mark)) => {
                            let newer = [&r.page, &r.pending].into_iter().flatten().any(|page| {
                                page.topics.iter().any(|row| {
                                    row.thread.id == id
                                        && row.thread.last_id.is_some_and(|last| last > post)
                                })
                            });
                            if newer {
                                continue;
                            }
                            let marked = !clear_mark
                                && r.page
                                    .as_ref()
                                    .and_then(|p| p.topics.iter().find(|x| x.thread.id == id))
                                    .is_some_and(|x| x.marked);
                            let keep = |row: &Unread| {
                                row.id != id || row.last_id.is_none_or(|last| last > post) || marked
                            };
                            if let Some(rows) = &mut r.unread {
                                rows.retain(&keep);
                            }
                            r.unread_needs.retain(keep);
                        }
                        None => {
                            if let Some(row) = r
                                .page
                                .as_ref()
                                .and_then(|p| p.topics.iter().find(|row| row.thread.id == id))
                                && let Some(unread) = &mut r.unread
                                && !unread.iter().any(|u| u.id == id)
                                && !r.unread_needs.iter().any(|u| u.id == id)
                            {
                                unread.push(row.thread.clone());
                            }
                        }
                    }
                }
            }
        }
    }
}

fn unread_rows(r: &Recent) -> Vec<(Unread, bool)> {
    let mut rows = Vec::new();
    for (u, needs) in r
        .unread_needs
        .iter()
        .map(|u| (u, true))
        .chain(r.unread.iter().flatten().map(|u| (u, false)))
    {
        if !rows.iter().any(|(row, _): &(Unread, bool)| row.id == u.id) {
            rows.push((u.clone(), needs));
        }
    }
    rows.sort_by_key(|a| std::cmp::Reverse((a.0.last_at, a.0.last_id)));
    rows
}

/// Apply writes made after a read began without hiding posts newer than the seen post.
fn reconcile(page: &mut recent::Recent, changes: &[(u64, Option<(u64, bool)>)]) {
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

/// A successful write changes every copy, even when the screen that sent it has been left.
pub(super) fn written(st: &mut State, origin: &str, id: u64, change: Option<(u64, bool)>) {
    // A scrolled page keeps its old preview, while its pending replacement can already know of
    // a newer post. Do not let a tell of the old preview clear that newer unread state.
    let newer = change.is_some_and(|(post, _)| st.screens.iter().any(|(_, screen)| {
        matches!(screen, Screen::Recent(r) if r.origin == origin &&
            [&r.page, &r.pending].into_iter().flatten().any(|page|
                page.topics.iter().any(|row| row.thread.id == id && row.thread.last_id.is_some_and(|last| last > post))))
    }));
    st.last.recent_write(origin, id, change);
    if newer {
        return;
    }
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
            if let Some((post, clear_mark)) = change {
                let marked = !clear_mark
                    && r.page
                        .as_ref()
                        .and_then(|p| p.topics.iter().find(|x| x.thread.id == id))
                        .is_some_and(|x| x.marked);
                let keep = |row: &Unread| {
                    row.id != id || row.last_id.is_none_or(|last| last > post) || marked
                };
                if let Some(rows) = &mut r.unread {
                    rows.retain(&keep);
                }
                r.unread_needs.retain(keep);
            } else if let Some(row) = r
                .page
                .as_ref()
                .and_then(|p| p.topics.iter().find(|row| row.thread.id == id))
                && let Some(unread) = &mut r.unread
                && !unread.iter().any(|u| u.id == id)
                && !r.unread_needs.iter().any(|u| u.id == id)
            {
                unread.push(row.thread.clone());
            }
        }
    }
}

fn refresh_unread_rows(r: &mut Recent, page: &recent::Recent, generation: u64) {
    // Recent's page and Home's unread list are separate reads. Only remove an existing row
    // when this page is at least as new as that row; do not introduce or reorder rows here.
    for unread in r.unread.iter().flatten().chain(r.unread_needs.iter()) {
        if let Some(row) = page.topics.iter().find(|row| {
            row.thread.id == unread.id && !row.unread &&
                matches!((row.thread.last_id, unread.last_id), (Some(fresh), Some(old)) if fresh >= old)
        }) && let Some(post) = row.thread.last_id {
            r.inbox_overrides.insert(unread.id, (generation, post));
        }
    }
    let keep = |unread: &Unread| {
        !r.inbox_overrides
            .get(&unread.id)
            .is_some_and(|(_, post)| unread.last_id.is_some_and(|last| last <= *post))
    };
    if let Some(unread) = &mut r.unread {
        unread.retain(&keep);
    }
    r.unread_needs.retain(keep);
}

fn load(st: &mut State, uid: u64, before: Option<u64>) {
    load_as(st, uid, before, false);
}

fn load_as(st: &mut State, uid: u64, before: Option<u64>, pull: bool) {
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
    let started = super::run(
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

fn land(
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

pub(super) fn tick(st: &mut State) -> bool {
    let uid = match super::layout::main_screen(st) {
        Screen::Recent(r) => r.uid,
        _ => return false,
    };
    load(st, uid, None);
    true
}

pub(super) fn pulled(st: &mut State) -> bool {
    let shown = match super::layout::main_screen(st) {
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
    let pull = super::pull::pulled(r.offset.get(), &mut r.armed);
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

pub(super) fn rows(r: &Recent) -> Vec<(u64, String)> {
    if r.filter_unread {
        return unread_rows(r)
            .into_iter()
            .map(|(u, _)| (u.id, u.title))
            .collect();
    }
    r.page
        .as_ref()
        .map(|p| {
            p.topics
                .iter()
                .map(|r| (r.thread.id, r.thread.title.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn view(r: &Recent, k: &Kit, back: bool, device: &Device) -> El {
    let mut header = card::bar(device);
    if back {
        header = header.child(super::icons::back(k));
    }
    header = header.child(card::title("Recent", device, k).key("recent-title"));
    let count = r.unread.as_ref().map(|_| unread_rows(r).len()).unwrap_or(0);
    let mut filters = row().w_full().flex_wrap().center_y().px(16.0).gap(8.0);
    for (unread, name) in [(false, "All"), (true, "Unread")] {
        let on = r.filter_unread == unread;
        let label = if unread && count > 0 {
            format!("Unread {count}")
        } else {
            name.to_owned()
        };
        let uid = r.uid;
        filters = filters.child(
            row()
                .key(if unread {
                    "recent-filter-unread"
                } else {
                    "recent-filter-all"
                })
                .min_h(44.0)
                .px(12.0)
                .radius(16.0)
                .center_y()
                .fill(if on { k.c.bg_deep } else { k.c.bg_base })
                .role("tab")
                .label(label.clone())
                .a11y_selected(on)
                .on_press(move |st: &mut State| {
                    if let Some(r) = find(st, uid) {
                        r.filter_unread = unread;
                        r.offset.set(0.0);
                    }
                })
                .child(
                    text(label)
                        .font(if on { k.ty.small_medium } else { k.ty.small })
                        .color(k.c.text_base),
                ),
        );
    }
    filters = filters.child(el().grow(1.0)).child(needs::recent_control(
        r.unread.as_deref().and_then(needs::read_through),
        &r.dismiss,
        k,
    ));
    // At most 1000 points wide and centred in the card, as Inbox's list; the scroll area below
    // stays the card's full width.
    let wide = device.pane[0] >= super::WIDE;
    let mut list = col()
        .key("recent-rows")
        .w_full()
        .max_w(1000.0)
        .children(r.pulling.then(|| {
            row().w_full().justify_center().py(8.0).child(
                Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("recent-pull-spinner"),
            )
        }));
    if r.filter_unread {
        if r.unread.is_none() {
            let message = if r.unread_pending {
                "Loading"
            } else {
                "Unread could not be read."
            };
            list = list.child(
                text(message)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .py(12.0),
            );
        } else {
            let rows = unread_rows(r);
            if rows.is_empty() {
                list = list.child(
                    text("All read.")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .px(16.0)
                        .py(12.0),
                );
            }
            for (i, (u, needs_you)) in rows.iter().enumerate() {
                if i > 0 {
                    list = list.child(
                        el().pl(62.0)
                            .pr(16.0)
                            .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden()),
                    );
                }
                list = list.child(needs::latest_entry(
                    u,
                    r.nav.as_ref(),
                    k,
                    true,
                    *needs_you,
                    true,
                    wide,
                ));
            }
        }
    } else {
        match &r.page {
            None => {
                let message = match r.error {
                    None => "Loading",
                    Some(RecentError::Unsupported) => "Update yard to see Recent.",
                    Some(_) => "Recent could not be read.",
                };
                list = list.child(
                    text(message)
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .px(16.0)
                        .py(12.0),
                );
                if matches!(r.error, Some(RecentError::Read(_))) {
                    let uid = r.uid;
                    list = list.child(
                        Button::new("Retry")
                            .on_press(move |st: &mut State| load(st, uid, None))
                            .build(k)
                            .key("recent-retry"),
                    );
                }
            }
            Some(page) if page.topics.is_empty() => {
                list = list.child(
                    text("No threads yet.")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .px(16.0)
                        .py(12.0),
                );
            }
            Some(page) => {
                {
                    for (i, row) in page.topics.iter().enumerate() {
                        list = list.child(needs::latest_entry(
                            &row.thread,
                            r.nav.as_ref(),
                            k,
                            row.unread,
                            row.owes.iter().any(|o| o == "owner"),
                            true,
                            wide,
                        ));
                        if i + 1 < page.topics.len() {
                            list =
                                list.child(el().pl(62.0).pr(16.0).child(
                                    el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden(),
                                ));
                        }
                    }
                }
                if let Some(before) = page.next_before {
                    let uid = r.uid;
                    list = list.child(
                        Button::new("Show older")
                            .disabled(r.busy)
                            .on_press(move |st: &mut State| load(st, uid, Some(before)))
                            .build(k)
                            .key("recent-older"),
                    );
                }
            }
        }
    }
    let offset = Rc::clone(&r.offset);
    let list = col()
        .key(if r.filter_unread {
            "recent-unread-list"
        } else {
            "recent-list"
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| offset.set(at.offset[1]))
        .child(row().w_full().justify_center().child(list));
    col()
        .key("recent-page")
        .w_full()
        .h_full()
        .child(header)
        .child(filters)
        .children(card::on(device).then(|| card::rule(device, k)))
        .child(card::follow(list, device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, click, compare, drawing, has, home_settled, kept, rect, runtime, texts,
        until,
    };
    use std::sync::Arc;

    fn open_page(
        fake: &Arc<Fake>,
        size: (f32, f32),
        theme: rune::ColorScheme,
    ) -> rune::Runtime<State> {
        for id in [11, 12, 14] {
            let mut thread: serde_json::Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap())
                    .unwrap();
            thread["id"] = id.into();
            thread["standing"] = false.into();
            fake.serve(&format!("/api/topics/{id}"), thread.to_string());
        }
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(move |st, _| {
            st.theme = theme;
            home::refresh(st);
        });
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        rt
    }

    #[test]
    fn seen_write_updates_recent_row_before_refresh() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(has(&rt, "recent-unread-11"));
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-11");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 11),
        );
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, url, _)| url.ends_with("/api/topics/11/seen"))
        });
        for _ in 0..100 {
            rt.frame(1.0 / 60.0);
        }
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(
            !has(&rt, "recent-unread-11"),
            "seen write succeeded but Recent is still unread"
        );
        fake.release_reads();
    }

    #[test]
    fn seen_after_leaving_thread_updates_reopened_recent_kept_copy() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        fake.hold_writes();
        click(&mut rt, "unread-11");
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, url, _)| url.ends_with("/api/topics/11/seen"))
        });
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "recent-unread-11"));
        fake.release_writes();
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        assert!(!has(&rt, "recent-unread-11"));
        rt.update(|st, _| {
            super::super::back(st);
            open(st);
        });
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-11"));
        assert!(
            !has(&rt, "recent-unread-11"),
            "reopened Recent must draw the kept read row"
        );
        fake.release_reads();
    }

    #[test]
    fn pending_page_keeps_seen_row_read_after_scrolling_to_top() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        let seed = page["topics"][0].clone();
        for id in 100..120 {
            let mut row = seed.clone();
            row["id"] = id.into();
            page["topics"].as_array_mut().unwrap().push(row);
        }
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let [x, y, w, h] = rect(&rt, "recent-list");
        rt.wheel(x + w / 2.0, y + h / 2.0, -80.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.scroll_offset_f64("recent-list").unwrap().1 > 1.0);
        rt.update(|st, _| {
            tick(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy && r.pending.is_some()),
        );
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-11");
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(!has(&rt, "recent-unread-11"));
        let [x, y, w, h] = rect(&rt, "recent-list");
        rt.wheel(x + w / 2.0, y + h / 2.0, 10000.0);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.scroll_offset_f64("recent-list").unwrap().1 <= 1.0);
        assert!(has(&rt, "unread-11"));
        assert!(
            !has(&rt, "recent-unread-11"),
            "pending page must retain the read state"
        );
        fake.release_reads();
    }

    #[test]
    fn seen_write_updates_the_recent_row_beside_the_thread_on_mac() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        assert!(has(&rt, "recent-unread-11"));
        click(&mut rt, "unread-11");
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        assert!(has(&rt, "unread-11"));
        assert!(!has(&rt, "recent-unread-11"));
        fake.release_reads();
    }

    #[test]
    fn older_recent_answer_cannot_undo_seen_but_newer_post_is_unread() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_next_read("/api/recent", page.to_string());
        let asked = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/recent"))
            .count();
        rt.update(|st, _| {
            tick(st);
        });
        until(&mut rt, |_| {
            fake.asked()
                .iter()
                .filter(|url| url.ends_with("/api/recent"))
                .count()
                > asked
        });
        click(&mut rt, "unread-11");
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        // The held answer is old; a read started after the write must see the write.
        page["topics"][3]["unread"] = false.into();
        fake.serve("/api/recent", page.to_string());
        // Keep a return refresh from masking the held answer before we inspect it.
        fake.hold_reads("/api/recent");
        fake.release_next_read();
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, screen)| matches!(screen, Screen::Recent(r) if !r.busy))
        });
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-11"));
        assert!(!has(&rt, "recent-unread-11"));
        page["topics"][3]["last_id"] = 1000.into();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        rt.update(|st, _| {
            tick(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(has(&rt, "recent-unread-11"));
    }

    #[test]
    fn failed_seen_write_does_not_make_the_row_read() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(500, r#"{"error":"no"}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        let ran = rt.state.ran;
        click(&mut rt, "unread-11");
        until(&mut rt, |st| st.ran > ran);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "recent-unread-11"));
        fake.release_reads();
    }

    #[test]
    fn direct_conversation_seen_updates_its_recent_row() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["id"] = 90.into();
        page["topics"][0]["last_id"] = 91.into();
        page["topics"][0]["direct_role"] = "coordinator".into();
        page["topics"][0]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-90");
        until(&mut rt, |st| st.last.recent_written(KEPT, 90) > 0);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(!has(&rt, "recent-unread-90"));
        fake.release_reads();
    }

    #[test]
    fn marking_an_open_thread_unread_restores_its_recent_row() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-11");
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        let version = rt.state.last.recent_written(KEPT, 11);
        rt.update(|st, _| super::super::thread::menu::mark_unread(st, 11));
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > version);
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "recent-unread-11"));
        fake.release_reads();
    }

    #[test]
    fn earlier_seen_answer_does_not_clear_a_newer_unread_mark() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        fake.hold_writes();
        click(&mut rt, "unread-11");
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, url, _)| url.ends_with("/api/topics/11/seen"))
        });
        rt.update(|st, _| written(st, KEPT, 11, None));
        let version = rt.state.last.recent_written(KEPT, 11);
        let ran = rt.state.ran;
        fake.release_writes();
        until(&mut rt, |st| st.ran > ran);
        assert_eq!(rt.state.last.recent_written(KEPT, 11), version);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "recent-unread-11"));
        fake.release_reads();
    }

    #[test]
    fn scrolled_refresh_updates_unread_without_reordering_or_losing_kept_state() {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let mut page: serde_json::Value =
                serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap())
                    .unwrap();
            let seed = page["topics"][0].clone();
            for id in 100..120 {
                let mut row = seed.clone();
                row["id"] = id.into();
                page["topics"].as_array_mut().unwrap().push(row);
            }
            page["topics"][3]["unread"] = true.into();
            fake.serve("/api/recent", page.to_string());
            let mut rt = open_page(&fake, size, rune::ColorScheme::Light);
            let [x, y, w, h] = rect(&rt, "recent-list");
            rt.wheel(x + w / 2.0, y + h / 2.0, -80.0);
            for _ in 0..20 {
                rt.frame(1.0 / 60.0);
            }
            assert!(rt.scroll_offset_f64("recent-list").unwrap().1 > 1.0);
            page["topics"][1]["unread"] = false.into();
            page["topics"][3]["last_id"] = 1000.into();
            page["topics"].as_array_mut().unwrap().reverse();
            fake.serve("/api/recent", page.to_string());
            rt.update(|st, _| {
                tick(st);
            });
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
            );
            let Screen::Recent(r) = rt.state.top() else {
                unreachable!()
            };
            assert_eq!(
                &rows(r).iter().map(|x| x.0).collect::<Vec<_>>()[..4],
                &[14, 13, 12, 11]
            );
            assert!(!r.page.as_ref().unwrap().topics[1].unread);
            assert!(!rt.state.last.recent(KEPT).unwrap().topics[1].unread);
            assert!(r.pending.is_some());
            rt.update(|st, _| written(st, KEPT, 11, Some((91, false))));
            let Screen::Recent(r) = rt.state.top() else {
                unreachable!()
            };
            assert!(
                r.page.as_ref().unwrap().topics[3].unread,
                "a newer pending post stays unread"
            );
            assert!(rt.state.last.recent(KEPT).unwrap().topics[3].unread);
        }
    }

    #[test]
    fn scrolled_unread_filter_drops_rows_that_a_recent_refresh_says_are_read() {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let mut page: serde_json::Value =
                serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap())
                    .unwrap();
            let seed = page["topics"][0].clone();
            let mut unread = Vec::new();
            let mut topics = Vec::new();
            for id in 100..120 {
                let mut row = seed.clone();
                row["id"] = id.into();
                row["last_id"] = id.into();
                row["unread"] = true.into();
                topics.push(row);
                unread.push(serde_json::json!({"id":id,"title":format!("Thread {id}"),"last_at":id,"last_id":id,"last":{"by":"design","line":"Message"}}));
            }
            page["topics"] = topics.into();
            fake.serve("/api/recent", page.to_string());
            fake.serve(
                "/api/inbox",
                serde_json::json!({"unread":unread,"needs":[]}).to_string(),
            );
            let mut rt = open_page(&fake, size, rune::ColorScheme::Light);
            click(&mut rt, "recent-filter-unread");
            assert!(texts(&rt).contains(&"Unread 20".to_owned()));
            let [x, y, w, h] = rect(&rt, "recent-unread-list");
            rt.wheel(x + w / 2.0, y + h / 2.0, -80.0);
            for _ in 0..20 {
                rt.frame(1.0 / 60.0);
            }
            assert!(rt.scroll_offset_f64("recent-unread-list").unwrap().1 > 1.0);
            page["topics"][1]["unread"] = false.into();
            fake.serve("/api/recent", page.to_string());
            rt.update(|st, _| {
                tick(st);
            });
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
            );
            assert!(texts(&rt).contains(&"Unread 19".to_owned()));
            let Screen::Recent(r) = rt.state.top() else {
                unreachable!()
            };
            assert!(!rows(r).iter().any(|row| row.0 == 101));
            rt.update(|st, _| sync_inbox(st));
            let Screen::Recent(r) = rt.state.top() else {
                unreachable!()
            };
            assert!(
                !rows(r).iter().any(|row| row.0 == 101),
                "the same Home snapshot must not restore it"
            );
        }
    }

    #[test]
    fn unread_filter_combines_needs_without_counting_parks_twice() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/inbox", r##"{"mark":0,"unread":[{"id":14,"title":"Other","last_at":10,"last_id":14,"last":{"by":"design","line":"Other"}}],"needs":[{"id":11,"title":"Need","kind":"question","unread":true,"last_at":20,"last_id":11,"last":"Need","last_from":"design"},{"kind":"park","title":"Park","unread":true},{"id":14,"title":"Other","unread":true,"last_at":10,"last_id":14,"last":"Other","last_from":"design"}]}"##);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["unread"] = true.into();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        click(&mut rt, "recent-filter-unread");
        assert!(has(&rt, "unread-11") && has(&rt, "unread-14"));
        assert!(texts(&rt).contains(&"Unread 2".to_owned()));
        fake.fail_reads("/api/inbox", Some(500));
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        assert!(
            has(&rt, "unread-11") && has(&rt, "unread-14"),
            "a later failure keeps the rows"
        );
        assert_eq!(
            match rt.state.top() {
                Screen::Recent(r) => rows(r),
                _ => unreachable!(),
            }
            .iter()
            .map(|r| r.0)
            .collect::<Vec<_>>(),
            [11, 14]
        );
        click(&mut rt, "unread-11");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 11),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(!has(&rt, "unread-11"));
        assert!(has(&rt, "unread-14"));
        assert!(texts(&rt).contains(&"Unread 1".to_owned()));
    }

    #[test]
    fn unread_empty_and_failed_reads_are_distinct() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/inbox", r#"{"needs":[],"unread":[]}"#);
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        click(&mut rt, "recent-filter-unread");
        assert!(texts(&rt).contains(&"All read.".to_owned()));
        assert!(!has(&rt, "recent-mark-all-read"));
        assert!(texts(&rt).contains(&"Unread".to_owned()));

        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/inbox", Some(500));
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        click(&mut rt, "recent-filter-unread");
        assert!(texts(&rt).contains(&"Unread could not be read.".to_owned()));
    }

    #[test]
    fn unread_mark_all_uses_inbox_write_and_leaves_needs_you() {
        let fake = Arc::new(Fake::console());
        let needs = r#"{"needs":[{"id":11,"title":"Need","unread":true,"last_at":20,"last_id":11,"last":"Need","last_from":"design"}],"unread":[]}"#;
        fake.serve("/api/inbox", r#"{"needs":[{"id":11,"title":"Need","unread":true,"last_at":20,"last_id":11,"last":"Need","last_from":"design"}],"unread":[{"id":14,"title":"Other","last_at":10,"last_id":14,"last":{"by":"design","line":"Other"}}]}"#);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["unread"] = true.into();
        page["topics"][3]["unread"] = true.into();
        fake.serve("/api/recent", page.to_string());
        fake.answer_writes(200, r#"{"ok":true,"marked":1}"#);
        fake.after_write("POST /api/seen?in=inbox", "/api/inbox", needs);
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        click(&mut rt, "recent-filter-unread");
        click(&mut rt, "recent-mark-all-read");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if unread_rows(r).len() == 1),
        );
        assert!(has(&rt, "unread-11"));
        assert!(!has(&rt, "unread-14"));
        assert_eq!(
            fake.written()
                .iter()
                .filter(|(_, url, _)| url.contains("/api/seen?in=inbox"))
                .count(),
            1
        );
        assert!(texts(&rt).contains(&"Unread 1".to_owned()));
    }

    #[test]
    fn the_list_preserves_order_and_distinguishes_read_rows_and_direct_targets() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(
            ids.iter().map(|r| r.0).collect::<Vec<_>>(),
            [14, 13, 12, 11]
        );
        assert!(has(&rt, "unread-14") && has(&rt, "unread-13"));
        assert!(!has(&rt, "recent-unread-14") && has(&rt, "recent-unread-13"));
        let page = match rt.state.top() {
            Screen::Recent(r) => r.page.as_ref().unwrap(),
            _ => unreachable!(),
        };
        assert!(page.topics[2].thread.direct_thread.is_none());
        assert!(page.topics[3].thread.direct_role.is_none());
        click(&mut rt, "unread-14");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 14),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-14"), "read threads stay in Recent");
    }

    #[test]
    fn recent_draws_on_phone_and_mac_in_both_themes() {
        for (size, width, theme, mode) in [
            (PHONE, "phone", rune::ColorScheme::Light, "light"),
            (PHONE, "phone", rune::ColorScheme::Dark, "dark"),
            (MAC, "mac", rune::ColorScheme::Light, "light"),
            (MAC, "mac", rune::ColorScheme::Dark, "dark"),
            ((320.0, 568.0), "narrow", rune::ColorScheme::Light, "light"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut rt = open_page(&fake, size, theme);
            if size.0 < super::super::WIDE {
                assert!(rect(&rt, "bar-inbox")[0] < rect(&rt, "bar-recent")[0]);
                assert!(rect(&rt, "bar-recent")[0] < rect(&rt, "bar-tickets")[0]);
            } else {
                assert!(rect(&rt, "needs-you")[1] < rect(&rt, "recent")[1]);
            }
            compare(&mut rt, &format!("recent-{width}-{mode}"));
            click(&mut rt, "recent-filter-unread");
            compare(&mut rt, &format!("recent-unread-{width}-{mode}"));
        }
    }

    #[test]
    fn recent_needs_you_tag_fits_its_words_on_phone() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["owes"] = serde_json::json!(["owner"]);
        fake.serve("/api/recent", page.to_string());
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let width = rect(&rt, "recent-needs-you-14")[2];
        assert!(
            width < 100.0,
            "needs you tag is {width} points wide, expected a compact label"
        );
    }

    #[test]
    fn recent_mac_first_row_is_inset_18_points_from_the_list() {
        let fake = Arc::new(Fake::console());
        let rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        let list_top = rect(&rt, "recent-list")[1];
        let first_picture_top = rect(&rt, "mark-owner")[1];
        assert!(
            (first_picture_top - list_top - 18.0).abs() < 0.5,
            "first picture {} pt below the list, expected 18",
            first_picture_top - list_top
        );
    }

    /// The gap in points between a row's header and its preview, which has no tag between them.
    fn gap_below_header(rt: &rune::Runtime<State>, id: u64) -> f32 {
        assert!(
            !has(rt, &format!("recent-needs-you-{id}")),
            "the row has a tag between its header and its preview"
        );
        let head = rect(rt, &format!("unread-head-{id}"));
        let latest = rect(rt, &format!("unread-latest-{id}"));
        latest[1] - (head[1] + head[3])
    }

    #[test]
    fn recent_rows_keep_12_and_2_below_900_points() {
        let fake = Arc::new(Fake::console());
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let list_top = rect(&rt, "recent-list")[1];
        let first_picture_top = rect(&rt, "mark-owner")[1];
        assert!(
            (first_picture_top - list_top - 12.0).abs() < 0.5,
            "first picture {} pt below the list, expected 12",
            first_picture_top - list_top
        );
        assert!(
            (gap_below_header(&rt, 14) - 2.0).abs() < 0.5,
            "gap {} pt, expected 2",
            gap_below_header(&rt, 14)
        );
    }

    #[test]
    fn recent_rows_have_6_points_between_lines_from_900_points() {
        let fake = Arc::new(Fake::console());
        let rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        assert!(
            (gap_below_header(&rt, 14) - 6.0).abs() < 0.5,
            "gap {} pt, expected 6",
            gap_below_header(&rt, 14)
        );
    }

    #[test]
    fn recent_list_is_at_most_1000_points_wide_and_centred_in_a_wide_card() {
        let fake = Arc::new(Fake::console());
        let rt = open_page(&fake, (1600.0, 900.0), rune::ColorScheme::Light);
        let card = rect(&rt, "recent-list");
        let rows = rect(&rt, "recent-rows");
        assert!(
            (rows[2] - 1000.0).abs() < 0.5,
            "list {} pt wide, expected 1000",
            rows[2]
        );
        let centre = |r: [f32; 4]| r[0] + r[2] / 2.0;
        assert!(
            (centre(rows) - centre(card)).abs() < 0.5,
            "list centre {} is not the card's {}",
            centre(rows),
            centre(card)
        );
    }

    /// The ink a keyed element is drawn in, from the drawing.
    fn ink(rt: &mut rune::Runtime<State>, key: &str) -> String {
        let d = drawing(rt);
        let line = d
            .lines()
            .find(|l| l.starts_with(&format!("{key} ")))
            .unwrap_or_else(|| panic!("no {key} in the drawing"));
        line.rsplit("ink=").next().unwrap_or_default().to_owned()
    }

    #[test]
    fn recent_read_preview_is_muted_and_unread_is_not() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert_eq!(ink(&mut rt, "unread-latest-14"), "#606060", "read row");
        assert_eq!(ink(&mut rt, "unread-latest-13"), "#202020", "unread row");
    }

    #[test]
    fn a_needs_you_row_has_its_tag_and_a_row_menu() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["owes"] = serde_json::json!(["owner"]);
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        assert!(has(&rt, "recent-needs-you-14"));
        let [x, y, w, h] = rect(&rt, "unread-14");
        rt.secondary_down(x + w / 2.0, y + h / 2.0);
        rt.secondary_up(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        for key in ["thread-rename", "thread-move", "thread-unsubscribe"] {
            assert!(has(&rt, key), "{key}");
        }
    }

    #[test]
    fn both_direct_rows_open_their_home_and_back_returns_to_recent() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][2]["unread"] = true.into();
        page["topics"][2]["direct_role"] = "coordinator".into();
        page["topics"][2]["direct_thread"] = serde_json::json!({"id": 12, "title": "Direct reply"});
        page["topics"][3]["unread"] = true.into();
        let seed = page["topics"][0].clone();
        for id in 100..120 {
            let mut row = seed.clone();
            row["id"] = id.into();
            page["topics"].as_array_mut().unwrap().push(row);
        }
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-12");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 12),
        );
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, u, _)| u.ends_with("/api/topics/12/seen"))
        });
        until(&mut rt, |st| st.last.recent_written(KEPT, 12) > 0);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(!has(&rt, "recent-unread-12"));
        fake.release_reads();
        let [x, y, w, h] = rect(&rt, "recent-list");
        rt.wheel(x + w / 2.0, y + h / 2.0, -80.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let before = rt.scroll_offset_f64("recent-list").unwrap().1;
        assert!(before > 1.0, "the phone list really scrolled");
        fake.hold_reads("/api/recent");
        click(&mut rt, "unread-11");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 11),
        );
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, u, _)| u.ends_with("/api/topics/11/seen"))
        });
        until(&mut rt, |st| st.last.recent_written(KEPT, 11) > 0);
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-11"));
        assert!(!has(&rt, "recent-unread-11"));
        fake.release_reads();
        let after = rt.scroll_offset_f64("recent-list").unwrap().1;
        assert!(
            (after - before).abs() < 1.0,
            "Back kept {before}, got {after}"
        );
    }

    #[test]
    fn rows_draw_even_when_navigation_fails() {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/nav", Some(500));
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(matches!(rt.state.top(), Screen::Recent(r) if r.nav.is_none()));
        for id in [14, 13, 12, 11] {
            assert!(has(&rt, &format!("unread-{id}")));
        }
    }

    #[test]
    fn pull_replaces_busy_read_and_discards_its_late_answer() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let inbox_reads = fake
            .asked()
            .iter()
            .filter(|url| url.ends_with("/api/inbox"))
            .count();
        fake.hold_reads("/api/recent");
        rt.update(|st, _| {
            tick(st);
        });
        let old = match rt.state.top() {
            Screen::Recent(r) => r.load_number,
            _ => unreachable!(),
        };
        rt.update(|st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(-64.0);
            assert!(pulled(st));
        });
        until(&mut rt, |_| fake.blocked() >= 2);
        until(&mut rt, |_| {
            fake.asked()
                .iter()
                .filter(|url| url.ends_with("/api/inbox"))
                .count()
                > inbox_reads
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "recent-pull-spinner"));
        assert!(
            matches!(rt.state.top(), Screen::Recent(r) if r.load_number == old + 1 && r.pulling)
        );
        rt.update(move |st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            let uid = r.uid;
            land(
                st,
                uid,
                old,
                None,
                Ok(recent::Recent {
                    topics: vec![],
                    next_before: None,
                }),
                None,
            );
            assert!(
                matches!(st.top(), Screen::Recent(r) if r.busy && r.pulling && !rows(r).is_empty())
            );
            assert!(!pulled(st));
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(0.0);
            pulled(st);
            assert!(matches!(st.top(), Screen::Recent(r) if r.armed));
        });
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(!has(&rt, "recent-pull-spinner"));
    }

    #[test]
    fn standing_direct_conversations_have_no_row_menu() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["direct_role"] = "flywheel".into();
        page["topics"][0]["direct_thread"] = serde_json::Value::Null;
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        let [x, y, w, h] = rect(&rt, "unread-14");
        rt.secondary_down(x + w / 2.0, y + h / 2.0);
        rt.secondary_up(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        for key in ["thread-rename", "thread-move", "thread-unsubscribe"] {
            assert!(!has(&rt, key), "{key}");
        }
    }

    #[test]
    fn phone_long_press_opens_the_inbox_menu() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let [x, y, w, h] = rect(&rt, "unread-14");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        rt.frame(0.8);
        rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
        rt.frame(1.0 / 60.0);
        for key in ["thread-rename", "thread-move", "thread-unsubscribe"] {
            assert!(has(&rt, key), "{key}");
        }
    }

    #[test]
    fn direct_rows_have_the_full_inbox_menu() {
        for id in [12, 11] {
            let fake = Arc::new(Fake::console());
            let mut rt = open_page(&fake, MAC, rune::ColorScheme::Light);
            let [x, y, w, h] = rect(&rt, &format!("unread-{id}"));
            rt.secondary_down(x + w / 2.0, y + h / 2.0);
            rt.secondary_up(x + w / 2.0, y + h / 2.0);
            rt.frame(1.0 / 60.0);
            for key in ["thread-rename", "thread-move", "thread-unsubscribe"] {
                assert!(has(&rt, key), "{id}: {key}");
            }
        }
    }

    #[test]
    fn recent_polls_while_shown_and_keeps_the_last_list_on_reopening() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let before = fake
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/recent"))
            .count();
        rt.frame(11.0);
        until(&mut rt, |_| {
            fake.asked()
                .iter()
                .filter(|u| u.ends_with("/api/recent"))
                .count()
                > before
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
        fake.hold_reads("/api/recent");
        rt.update(|st, _| open(st));
        assert!(matches!(rt.state.top(), Screen::Recent(r) if r.page.is_some()));
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
    }

    #[test]
    fn empty_failure_retry_and_old_server_are_distinct() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/recent", r#"{"topics":[],"next_before":null}"#);
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(texts(&rt).contains(&"No threads yet.".to_owned()));
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/recent", Some(500));
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(has(&rt, "recent-retry"));
        fake.fail_reads("/api/recent", None);
        click(&mut rt, "recent-retry");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(has(&rt, "unread-14"));
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/recent", Some(404));
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(texts(&rt).contains(&"Update yard to see Recent.".to_owned()));
        assert!(!has(&rt, "recent-retry"));
    }

    #[test]
    fn refresh_keeps_scrolled_rows_in_place_and_later_failure_keeps_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"].as_array_mut().unwrap().reverse();
        let page: recent::Recent = serde_json::from_value(page).unwrap();
        rt.update(move |st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(100.0);
            let uid = r.uid;
            let number = r.load_number;
            land(st, uid, number, None, Ok(page), None);
        });
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 14);
        rt.update(|st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(0.0);
            pulled(st);
        });
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 11);
        fake.fail_reads("/api/recent", Some(500));
        rt.update(|st, _| {
            tick(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 11);
    }

    #[test]
    fn show_older_appends_a_page_and_keeps_read_rows() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        let seed = page["topics"][0].clone();
        page["topics"] = serde_json::Value::Array(
            (100..130)
                .rev()
                .map(|id| {
                    let mut row = seed.clone();
                    row["id"] = id.into();
                    row
                })
                .collect(),
        );
        page["next_before"] = 11.into();
        fake.serve("/api/recent", page.to_string());
        page["topics"].as_array_mut().unwrap().truncate(1);
        page["topics"][0]["id"] = 7.into();
        page["next_before"] = serde_json::Value::Null;
        fake.serve("/api/recent?before=11", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let rect = rect(&rt, "recent-list");
        rt.wheel(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0, -2000.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "recent-older");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids.len(), 31);
        assert_eq!(ids.first().unwrap().0, 129);
        assert_eq!(ids.last().unwrap().0, 7);
        rt.update(|st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(0.0);
            tick(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(
            matches!(rt.state.top(), Screen::Recent(r) if rows(r).len() == 31 && rows(r).last().unwrap().0 == 7)
        );
        assert!(!has(&rt, "recent-older"));
    }
}
