//! A role's page as one conversation (console-api.md, Direct; app.md, Direct): the top-level
//! posts of the role's standing topic with the owner are drawn as the conversation's own
//! messages, in time order, each with Reply, and the standing topic's root, `yardd`'s opening
//! note, is not drawn. A message with a thread is an entry with its fold and its own thread
//! screen, at its own place in time (D-998-1). A thread split out of it stays an entry with its
//! fold, at its root's `at` (D-844-1).

use crate::ui::model_pick;
use rune::{El, col, el, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Kit, Markdown};

use super::entry::{entry_with, marked_sign};
use super::{Channel, find, home, mark_of};
use crate::client::nav::Nav;
use crate::client::thread::{self, Post};
use crate::client::topics::{DmThread, Page, Row};
use crate::client::{Fetch, ReadError};
use crate::ui::about;
use crate::ui::post_actions::{self, At};
use crate::ui::thread::tick::{self, On, Tick};
use crate::ui::{Fit as _, State, links};

/// What a read of the standing topic found: its top-level posts after the root.
pub(super) struct Standing {
    pub(crate) posts: Result<Vec<Post>, ReadError>,
}

/// Reads the standing topic `page` names, when it names one. It tells `yardd` nothing: the owner
/// has seen a post once it is on screen ([`shown`]).
pub(super) fn read(fetch: &dyn Fetch, origin: &str, page: &Page) -> Option<Standing> {
    let id = page.standing?;
    // A post in a message's thread is drawn in that thread, not in the conversation (D-998-1).
    let posts = thread::get(fetch, origin, id).map(|t| {
        t.posts
            .into_iter()
            .skip(1)
            .filter(|p| p.thread.is_none())
            .collect()
    });
    Some(Standing { posts })
}

/// The message `id` was laid out at `rect`; `newest` when it is the conversation's last.
fn laid(st: &mut State, id: u64, rect: [f32; 4], newest: bool, entry: bool) {
    if let Some(c) = find(st) {
        // A message with a thread is placed by its entry.
        if !entry {
            c.rects.insert(id, rect);
        }
        if newest {
            c.foot = Some((id, rect));
        }
    }
    if newest {
        check(st);
    }
}

/// Whether the conversation's newest message, as last laid out, has its foot within the list's
/// viewport while the window is on screen and the app in front: then the owner can see it, and
/// `yardd` is told so (console-api.md, Direct; app.md, Direct). A post off screen, one that
/// arrived while the owner read further up, or one drawn while the window was hidden or the app
/// behind another, stays unread. Checked when the message or the viewport is laid out, whichever
/// comes second, and when the window shows again or the app comes to the front.
pub(crate) fn check(st: &mut State) {
    if st.hidden || st.behind {
        return;
    }
    let Some(c) = find(st) else {
        return;
    };
    // A kept page is drawn once before it is put where it was left.
    let newest = c.messages.last().map(|p| p.id);
    if c.restore.is_none()
        && at_foot(c)
        && newest == c.foot.map(|(id, _)| id)
        && newest.is_some_and(|id| c.near.contains(&id))
    {
        mark(st);
    }
}

/// Whether the foot of the message last laid out is within the list's viewport.
fn at_foot(c: &super::Channel) -> bool {
    let (Some([_, top, _, vh]), Some((_, [_, y, _, h]))) = (c.view, c.foot) else {
        return false;
    };
    let foot = y + h;
    foot >= top && foot <= top + vh + 1.0
}

/// Holds the role's unread count in `nav`, a read of Home's lists that just landed, at what Home
/// draws, while the conversation is open at its foot with the window on screen and a post of it
/// is yet to be marked seen. The nav read starts with the page's own, so it can land first, with
/// a post counted unread that the page is about to draw and mark: the count and the bold of the
/// role's row would go up and down again (app.md, Direct). The count is read again once the tell
/// answers, or at once when no tell is to come ([`settled`]).
pub(crate) fn hold(st: &mut State, nav: &mut Nav) {
    if st.hidden || st.behind {
        return;
    }
    let Some(c) = find(st) else {
        return;
    };
    let super::Place::Role(role) = c.place.clone() else {
        return;
    };
    let owed = c.messages.last().is_some_and(|p| p.id > c.marked);
    if !at_foot(c) || !(c.fresh.is_some() || owed) {
        return;
    }
    let drawn = home::nav_now(st)
        .and_then(|n| n.direct.iter().find(|d| d.role == role))
        .map(|d| d.unread);
    let (Some(drawn), Some(d)) = (drawn, nav.direct.iter_mut().find(|d| d.role == role)) else {
        return;
    };
    if d.unread > drawn {
        d.unread = drawn;
        if let Some(c) = find(st) {
            c.held = true;
        }
    }
}

/// The page's read of the conversation landed: a count held ([`hold`]) is let go, and Home's nav
/// read again, unless a post at the foot is yet to be marked seen, whose answer does it.
pub(super) fn settled(st: &mut State) {
    let attended = !st.hidden && !st.behind;
    let Some(c) = find(st).filter(|c| c.held) else {
        return;
    };
    let owed = c.messages.last().is_some_and(|p| p.id > c.marked);
    if attended && owed && at_foot(c) {
        return;
    }
    c.held = false;
    home::refresh(st);
}

/// Tells `yardd` the newest standing post is seen, when it has not been told. One tell is out at
/// a time; a failed one is made again the next time the post is laid out. Once `yardd` has it,
/// Home's nav is read again: the role's count in the sidebar and Home was read with the post
/// still unread, and would otherwise stay up until Home's next read.
fn mark(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    let (Some(id), Some(post)) = (c.standing, c.messages.last().map(|p| p.id)) else {
        return;
    };
    if c.marking || post <= c.marked {
        return;
    }
    c.marking = true;
    let (place, origin) = (c.place.clone(), c.origin.clone());
    let version = st.last.recent_unread_version(&origin, id);
    let from = origin.clone();
    let started = crate::ui::run(
        st,
        move |fetch| thread::seen(fetch, &from, id, post, 0),
        move |st, answer, _| {
            let ok = answer.is_ok();
            if ok && st.last.recent_unread_version(&origin, id) == version {
                crate::ui::recent::written(st, &origin, id, Some((post, false)));
            }
            if let Some(c) = find(st).filter(|c| c.place == place) {
                c.marking = false;
                if ok {
                    c.marked = c.marked.max(post);
                }
                // A post drawn at the foot while this tell was out is told next; the nav is read
                // after that tell, not between, so it never counts that post unread.
                if ok {
                    check(st);
                }
                if let Some(c) = find(st).filter(|c| !c.marking && (ok || c.held)) {
                    c.held = false;
                    home::refresh(st);
                }
            }
        },
    );
    if !started && let Some(c) = find(st) {
        c.marking = false;
    }
}

/// A thread row, or a message of the standing topic, in the order they are drawn.
pub(super) enum Item<'a> {
    Thread(&'a Row),
    Message(&'a Post),
}

impl Item<'_> {
    pub(crate) fn at(&self) -> i64 {
        match self {
            Item::Thread(r) => r.at,
            Item::Message(p) => p.at,
        }
    }
}

/// The rows, in the order they were read, with the messages placed among them by time: a row
/// sits at its root's `at`, so a reply in a split thread does not move it (D-844-1).
pub(super) fn merged<'a>(rows: &'a [Row], messages: &'a [Post]) -> Vec<Item<'a>> {
    let mut out = Vec::with_capacity(rows.len() + messages.len());
    let mut posts = messages.iter().peekable();
    for r in rows {
        while let Some(p) = posts.next_if(|p| p.at < r.at) {
            out.push(Item::Message(p));
        }
        out.push(Item::Thread(r));
    }
    out.extend(posts.map(Item::Message));
    out
}

/// What the thread screen of message `p` is called: its first line.
pub(in crate::ui) fn title(p: &Post) -> String {
    p.headline
        .clone()
        .unwrap_or_else(|| p.text.lines().next().unwrap_or_default().to_owned())
}

/// Message `p` with its thread `t`, as the entry a split thread is drawn as.
fn as_row(p: &Post, t: &DmThread) -> Row {
    Row {
        id: p.id,
        activity: Vec::new(),
        role_machines: Vec::new(),
        reactions: p.reactions.clone(),
        title: title(p),
        kind: p.kind.clone(),
        for_names: Vec::new(),
        fyi: Vec::new(),
        state: "open".to_owned(),
        at: p.at,
        last_at: t.last_at,
        from: Some(p.sender.clone()),
        work: None,
        replies: t.replies,
        owes: Vec::new(),
        root_text: p.text.clone(),
        root_more: false,
        root_edited: p.edited,
        root_files: p.files.clone(),
        // `threads[]` names no subscribers: the reply line draws the owner and who replied
        // (console-api.md, The reply line).
        subscribers: std::iter::once("owner".to_owned())
            .chain(t.repliers.iter().cloned())
            .collect(),
        unread: t.unread > 0 || t.marked,
        marked: t.marked,
        // Its menu is the post's, which has no Mark read.
        last_id: None,
        // A message's own row is built here, not read from the thread list, so it has no place.
        place: None,
        standup: None,
        ticket: p.ticket.clone(),
        ticket_title: p.ticket_title.clone(),
        root_picked_up: Some(p.picked_up.clone()),
        root_picked_up_by_all: p.picked_up_by_all,
    }
}

/// One message of standing topic `standing`: who wrote it, the time, its text, its files and its
/// reactions. It carries a post's actions (`post_actions::wrap`): a swipe right or Reply opens
/// the thread rooted at it, whose box replies there (D-998-1), and a long press or a right click
/// opens its menu. A message whose thread has a post (`fold`) is drawn as its thread's entry,
/// with the fold, and a press opens the thread.
#[allow(clippy::too_many_arguments)]
pub(super) fn message(
    p: &Post,
    fold: Option<&DmThread>,
    standing: u64,
    newest: bool,
    c: &Channel,
    k: &Kit,
    phone: bool,
    now: i64,
) -> El {
    let (origin, nav) = (c.origin.as_str(), c.nav.as_ref());
    let out = match fold {
        Some(t) => {
            // The entry keeps the message's Markdown and links, as the message alone has them.
            let at = at_of(p, standing);
            let tick = Tick::of(On::Channel, p);
            let image = crate::ui::image::has_tile(&p.files);
            let root = markdown(p, tick.as_ref(), image, at, nav, k);
            el().w_full().child(entry_with(
                &as_row(p, t),
                None,
                origin,
                nav,
                k,
                phone,
                false,
                &c.ticks,
                match &c.place {
                    super::Place::Role(role) => Some(role.as_str()),
                    _ => None,
                },
                Some(root),
                now,
            ))
        }
        None => {
            let marked = c.unread_marks.contains(&p.id);
            alone(p, marked, standing, c, k, phone, now)
        }
    };
    let entry = fold.is_some();
    if entry && !newest {
        return out;
    }
    // Nothing drawn depends on where it is or on the tell, so a scroll commits no new view.
    let id = p.id;
    out.on_layout_tx(move |st: &mut State, rect, tx| {
        laid(st, id, rect, newest, entry);
        tx.live_only();
    })
}

/// Where message `p` of standing topic `standing` stands.
fn at_of(p: &Post, standing: u64) -> At {
    At {
        thread: standing,
        post: p.id,
        entry: false,
        root: false,
        direct: true,
    }
}

/// A message with no thread; `marked` when it holds the owner's unread mark.
fn alone(p: &Post, marked: bool, standing: u64, c: &Channel, k: &Kit, phone: bool, now: i64) -> El {
    let time = crate::time::row(p.at, now, crate::ui::local);
    let (origin, nav) = (c.origin.as_str(), c.nav.as_ref());
    let tick = Tick::of(On::Channel, p);
    let image = crate::ui::image::has_tile(&p.files);
    let (said, ticked) = markdown(p, tick.as_ref(), image, at_of(p, standing), nav, k);
    let at = at_of(p, standing);
    let mut head = row()
        .gap(8.0)
        .center_y()
        .child(
            text(home::name(&p.sender))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .fit(k),
        )
        .child(text(time.clone()).font(k.ty.small).color(k.c.text_faint))
        .children(crate::ui::conversation::model_name(p, nav, k));
    // At a large text size the model's name goes to a line of its own.
    if p.model.is_some() {
        head = head.flex_wrap();
    }
    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(head)
        .children(
            about::words(p.ticket.as_deref(), p.ticket_title.as_deref())
                .zip(p.ticket.clone())
                .map(|(words, ticket)| {
                    about::link(format!("about-{}", p.id), ticket, words, false, k, phone)
                }),
        )
        .child(said);
    if p.edited {
        body = body.child(crate::ui::thread::history::mark(p.id, p.id, k, phone));
    }
    if let Some(files) = crate::ui::image::on_post(origin, at, &p.files, k) {
        body = body.child(files);
    }
    if let Some(tick) = tick.as_ref().filter(|_| !ticked) {
        body = body.child(tick.own_line(k));
    }
    if let Some(chips) = post_actions::chips(at, &p.reactions, k) {
        body = body.child(chips);
    }
    body = body.children(tick.and_then(|t| t.said(&c.ticks, k)));
    if marked {
        body = body.child(marked_sign(p.id, k));
    }
    let out = row()
        .key(format!("message-{}", p.id))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .child(crate::ui::image::face::button(
            mark_of(nav, &p.sender, 28.0, k),
            &p.sender,
            nav.and_then(|n| n.drawn(&p.sender)),
            28.0,
        ))
        .child(body);
    let mut label = format!("{}, {time}", home::name(&p.sender));
    if let Some(model) = model_pick::written_by(p, nav) {
        label = format!("{label}, {model}");
    }
    post_actions::wrap(at, label, out, k)
}

/// A post's text as the thread draws it: Markdown, with each reference a link to its thing, and
/// `tick` after its last word; and whether the tick went there ([`tick::drawn`]).
pub(super) fn markdown(
    p: &Post,
    tick: Option<&Tick>,
    image: bool,
    at: At,
    nav: Option<&Nav>,
    k: &Kit,
) -> (El, bool) {
    markdown_text(
        &p.text,
        (p.repo.as_deref(), &p.skills),
        tick,
        image,
        at,
        false,
        nav,
        k,
    )
}

/// Draw the text of a post, including a channel's locally shortened root, with the repo its
/// references are of and the skills it brought.
#[allow(clippy::too_many_arguments)]
pub(super) fn markdown_text(
    body: &str,
    (repo, skills): (Option<&str>, &[String]),
    tick: Option<&Tick>,
    image: bool,
    at: At,
    cut: bool,
    nav: Option<&Nav>,
    k: &Kit,
) -> (El, bool) {
    let (body, unfinished) = if cut {
        crate::ui::link_cut::protect_unfinished_url(body)
    } else {
        (body.to_owned(), None)
    };
    let shown = links::link(
        &body,
        &links::Known::of(nav, None, repo).with_skills(skills),
    );
    let doc = crate::ui::code::Doc::new(format!(
        "at-{}-{}-{}-{}",
        at.thread, at.post, at.entry, at.direct
    ));
    let doc = if cut { doc.cut_post(at) } else { doc };
    let (drawn, ticked) = tick::drawn(shown, tick, image, doc, k, |shown| {
        Markdown::new(shown)
            .scroll_wide(true)
            .html_as_text(true)
            .wrap_anywhere(true)
            .missing_image(MissingImage::AltText)
            .selectable(!post_actions::phone() || at.entry)
            .link_targets(move |url| unfinished.as_deref() != Some(url))
            .on_link_tx(links::press)
            .link_pill(links::skill_pill)
    });
    let drawn = crate::ui::theme::select_tree(drawn, k);
    let out = el()
        .key(format!("body-{}", at.post))
        .w_full()
        .min_w(0.0)
        .on_selection_change(post_actions::selected(at))
        .child(drawn);
    (out, ticked)
}

#[cfg(test)]
#[path = "direct_tests.rs"]
pub(in crate::ui::channel) mod tests;
