//! One entry of a channel's list: the thread's starter, its root, the line of replies, and the
//! foot the dwell watches (t-833), with the day line and the times they use.

use rune::{El, col, el, row, text};
use rune_kit::Kit;

use super::unread::read_one;
use super::{find, home, mark};
use crate::client::nav::Nav;
use crate::client::topics::Row;
use crate::ui::{Fit as _, State};

/// "2 Dec", the day of `at` in the device's zone.
pub(super) fn day(at: i64) -> String {
    crate::ui::when(at)
        .rsplit_once(' ')
        .map_or_else(String::new, |(d, _)| d.to_owned())
}

/// "14:05".
pub(super) fn hm(at: i64) -> String {
    crate::ui::when(at)
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .to_owned()
}

pub(in crate::ui) fn mark_of(nav: Option<&Nav>, who: &str, size: f32, k: &Kit) -> El {
    mark::view(
        nav.and_then(|n| n.mark(who)),
        nav.and_then(|n| n.picture(who)),
        who,
        size,
        false,
        k,
    )
}

/// The line under an entry: the reply count, the marks of up to three roles that replied, the
/// latest first, and the time of the last reply; bold with a dot when it holds new replies.
fn replies(r: &Row, nav: Option<&Nav>, k: &Kit) -> Option<El> {
    if r.replies == 0 {
        return None;
    }
    let new = r.new_replies();
    let words = match r.replies {
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    let mut line = row().key(format!("replies-{}", r.id)).gap(6.0).center_y();
    if new {
        line = line.child(
            el().key(format!("new-{}", r.id))
                .w(6.0)
                .h(6.0)
                .radius(3.0)
                .fill(k.c.text_base)
                .a11y_hidden(),
        );
    }
    line = line.child(
        text(words)
            .font(if new { k.ty.small_medium } else { k.ty.small })
            .color(if new { k.c.text_base } else { k.c.text_muted }),
    );
    for who in &r.repliers {
        line = line.child(mark_of(nav, who, 16.0, k));
    }
    Some(
        line.child(
            text(format!("Last reply {}", hm(r.last_at)))
                .font(if new { k.ty.small_medium } else { k.ty.small })
                .color(k.c.text_faint),
        ),
    )
}

/// One thread: who started it, with the "needs you" tag, the time, the root's text with "Show
/// more" when it was cut, the root's files as a post draws them, and the line of replies. A
/// press opens the thread.
pub(super) fn entry(r: &Row, origin: &str, nav: Option<&Nav>, k: &Kit) -> El {
    entry_with(r, origin, nav, k, None)
}

/// [`entry`] with the root drawn as `root` when given: a Direct message with a thread keeps its
/// Markdown and links (direct.rs), where a channel's root is plain text.
pub(super) fn entry_with(r: &Row, origin: &str, nav: Option<&Nav>, k: &Kit, root: Option<El>) -> El {
    let from = r.from.clone().unwrap_or_else(|| "owner".into());
    let mut head = row()
        .gap(8.0)
        .center_y()
        .child(
            text(home::name(&from))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .fit(k),
        );
    if r.needs_you() {
        head = head.child(
            el().key(format!("needs-you-{}", r.id))
                .px(6.0)
                .py(1.0)
                .radius(4.0)
                .fill(k.c.warning.bg)
                .child(text("needs you").font(k.ty.small_medium).color(k.c.warning.fg)),
        );
    }
    head = head.child(text(hm(r.at)).font(k.ty.small).color(k.c.text_faint));
    let id = r.id;
    // The foot of an entry with no reply: "Show more" when the root is cut, else its last part.
    let foot = move |part: El| {
        part.on_layout(move |st: &mut State, rect: [f32; 4]| {
            if let Some(c) = find(st) {
                c.feet.insert(id, rect);
            }
        })
    };
    let alone = r.replies == 0;
    let files = crate::ui::image::on_post(origin, &r.root_files, k);
    let root = root.unwrap_or_else(|| {
        text(r.root_text.clone())
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap()
    });
    let root_is_foot = alone && !r.root_more && files.is_none();
    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(head)
        .child(if root_is_foot { foot(root) } else { root });
    if r.root_more {
        let more = text("Show more")
            .font(k.ty.small_medium)
            .color(k.c.text_muted)
            .key(format!("more-{}", r.id));
        body = body.child(if alone { foot(more) } else { more });
    }
    if let Some(files) = files {
        body = body.child(if alone && !r.root_more { foot(files) } else { files });
    }
    let at = crate::ui::post_actions::At {
        thread: r.id,
        post: r.id,
        entry: true,
        root: false,
        direct: false,
    };
    if let Some(chips) = crate::ui::post_actions::chips(at, &r.reactions, k) {
        body = body.child(chips);
    }
    if let Some(line) = replies(r, nav, k) {
        body = body.child(line);
    }
    let title = r.title.clone();
    let entry = row()
        .key(format!("entry-{id}"))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .role("button")
        .label(r.title.clone())
        .on_press(move |st: &mut State| {
            if let Some(origin) = st.kept() {
                // Opening the thread reads it: the thread tells `yardd` (thread.rs).
                read_one(st, id);
                crate::ui::thread::open(st, origin, id, title.clone())
            }
        })
        .on_layout(move |st: &mut State, rect: [f32; 4]| {
            if let Some(c) = find(st) {
                c.rects.insert(id, rect);
            }
        })
        .child(mark_of(nav, &from, 28.0, k))
        .child(body);
    crate::ui::post_actions::wrap(at, r.title.clone(), entry, k)
}

pub(super) fn day_line(words: String, k: &Kit) -> El {
    row()
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(4.0)
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden())
        .child(text(words).font(k.ty.small_medium).color(k.c.text_faint))
        .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden())
}
