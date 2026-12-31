//! Recent filter controls and rows.

use super::*;

pub(crate) fn rows(r: &Recent) -> Vec<(u64, String)> {
    match r.filter {
        Filter::Unread => {
            let rows = unread_rows(r).into_iter();
            return rows.map(|(u, _)| (u.id, u.title)).collect();
        }
        // Its threads; a park and a confirm card are not one.
        Filter::NeedsYou => {
            return needs::threads(r.owed.as_deref().unwrap_or_default(), &r.dismiss);
        }
        Filter::All => {}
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

/// The line between two rows, from the text's edge.
pub(crate) fn divider(k: &Kit) -> El {
    el().pl(62.0)
        .pr(16.0)
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
}

/// One filter's pill, with its count beside its name when it has one.
pub(super) fn pill(r: &Recent, filter: Filter, count: usize, k: &Kit) -> El {
    let (key, name, ink) = match filter {
        Filter::All => ("recent-filter-all", "All", k.c.text_base),
        Filter::Unread => ("recent-filter-unread", "Unread", k.c.text_base),
        Filter::NeedsYou => ("recent-filter-needs", "Needs you", k.c.warning.fg),
    };
    let on = r.filter == filter;
    let label = match count {
        0 => name.to_owned(),
        n => format!("{name} {n}"),
    };
    let uid = r.uid;
    let words = if on { k.c.bg_base } else { k.c.text_base };
    row()
        .key(key)
        .min_h(44.0)
        .px(12.0)
        .gap(6.0)
        .radius(22.0)
        .center()
        .fill(if on { k.c.text_base } else { k.c.bg_deep })
        .role("tab")
        .label(label)
        .a11y_selected(on)
        .on_press(move |st: &mut State| {
            if let Some(r) = find(st, uid)
                && r.filter != filter
            {
                needs::stop_selecting(&mut r.dismiss);
                r.filter = filter;
                r.offset.set(0.0);
            }
        })
        .child(text(name).font(k.ty.small_medium).color(words))
        .children((count > 0).then(|| {
            text(count.to_string())
                .font(k.ty.small_medium)
                .color(if on { k.c.bg_base } else { ink })
        }))
}

/// The head: "Recent", the pills (beside the title from 900 points, else under it) and, at the
/// right, "Mark all read" or on Needs you "Select".
pub(super) fn head(r: &Recent, k: &Kit, back: bool, wide: bool, device: &Device) -> El {
    let unread = r.unread.as_ref().map_or(0, |_| unread_rows(r).len());
    let owed = r.owed.as_deref().unwrap_or_default();
    let needs_you = r
        .owed
        .as_ref()
        .map_or(0, |o| needs::count(o, &r.recorded, &r.dismiss));
    let pills = row()
        .key("recent-filters")
        .flex_wrap()
        .gap(8.0)
        .max_w_full()
        .child(pill(r, Filter::All, 0, k))
        .child(pill(r, Filter::Unread, unread, k))
        .child(pill(r, Filter::NeedsYou, needs_you, k));
    let control = match r.filter {
        Filter::NeedsYou => needs::select_button(owed, &r.dismiss, k),
        _ => Some(needs::recent_control(
            r.unread.as_deref().and_then(needs::read_through),
            &r.dismiss,
            k,
        )),
    };
    let mut top = card::bar(device).flex_wrap();
    if back {
        top = top.child(crate::ui::icons::back(k));
    }
    top = top.child(card::title("Recent", device, k).key("recent-title"));
    let (beside, under) = if wide {
        (Some(pills), None)
    } else {
        (None, Some(row().w_full().px(16.0).pb(4.0).child(pills)))
    };
    top = top.children(beside).child(el().grow(1.0)).children(control);
    col().w_full().child(top).children(under)
}

/// All's rows: what `/api/recent` lists, with Show older.
pub(super) fn all(r: &Recent, k: &Kit, wide: bool, now: i64) -> Vec<El> {
    let Some(page) = &r.page else {
        let message = match r.error {
            None => "Loading",
            Some(RecentError::Unsupported) => "Update yard to see Recent.",
            Some(_) => "Recent could not be read.",
        };
        let mut rows = vec![needs::quiet(message, k)];
        if matches!(r.error, Some(RecentError::Read(_))) {
            let uid = r.uid;
            rows.push(
                Button::new("Retry")
                    .on_press(move |st: &mut State| load(st, uid, None))
                    .build(k)
                    .key("recent-retry"),
            );
        }
        return rows;
    };
    let mut rows = Vec::new();
    if page.topics.is_empty() {
        rows.push(needs::quiet("No threads yet.", k));
    }
    for (i, row) in page.topics.iter().enumerate() {
        if i > 0 {
            rows.push(divider(k));
        }
        rows.push(needs::latest_entry(
            &row.thread,
            r.nav.as_ref(),
            k,
            row.unread,
            row.owes.iter().any(|o| o == "owner"),
            wide,
            None,
            now,
        ));
    }
    if let Some(before) = page.next_before {
        let uid = r.uid;
        rows.push(
            Button::new("Show older")
                .disabled(r.busy)
                .on_press(move |st: &mut State| load(st, uid, Some(before)))
                .build(k)
                .key("recent-older"),
        );
    }
    rows
}

pub(super) fn unread(r: &Recent, k: &Kit, wide: bool, now: i64) -> Vec<El> {
    if r.unread.is_none() {
        let message = if r.unread_pending {
            "Loading"
        } else {
            "Unread could not be read."
        };
        let mut rows = vec![needs::quiet(message, k)];
        if !r.unread_pending {
            rows.push(
                Button::new("Retry")
                    .on_press(home::refresh)
                    .build(k)
                    .key("recent-unread-retry"),
            );
        }
        return rows;
    }
    let mut rows = Vec::new();
    for (i, (u, needs_you)) in unread_rows(r).iter().enumerate() {
        if i > 0 {
            rows.push(divider(k));
        }
        let nav = r.nav.as_ref();
        rows.push(needs::latest_entry(
            u, nav, k, true, *needs_you, wide, None, now,
        ));
    }
    if rows.is_empty() {
        rows.push(needs::quiet("All read.", k).key("all-read"));
    }
    rows
}

/// The rows Needs you's entries draw from: the Inbox's, and for a thread it gives no row,
/// Recent's own read where that is as new as the entry: the refresh a scrolled list holds back
/// (`Recent::pending`) first, then the page drawn.
pub(super) fn needs_rows(r: &Recent, owed: &[Owed]) -> Vec<Unread> {
    let mut rows = r.needs_threads.clone();
    for t in owed {
        if rows.iter().any(|u| u.id == t.id) {
            continue;
        }
        let reads = r.pending.iter().chain(&r.page);
        let held = reads
            .flat_map(|p| &p.topics)
            .find(|row| row.thread.id == t.id && row.thread.last_id >= t.last_id);
        if let Some(row) = held {
            let mut thread = row.thread.clone();
            thread.read = !(row.unread || row.marked);
            rows.push(thread);
        }
    }
    rows
}

pub(super) fn needs_you(r: &Recent, k: &Kit, wide: bool, device: &Device) -> Vec<El> {
    match (&r.owed, &r.nav) {
        (Some(owed), Some(nav)) => needs::rows(
            owed,
            &r.recorded,
            &needs_rows(r, owed),
            nav,
            &r.dismiss,
            !device.phone,
            wide,
            k,
            (device.now)(),
        ),
        _ if r.needs_pending => vec![needs::quiet("Loading", k)],
        _ => vec![home::needs_failed(k)],
    }
}
