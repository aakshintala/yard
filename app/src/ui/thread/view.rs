//! Drawing a thread and its posts; edit this file for the thread screen layout.

use super::*;
use crate::ui::Fit as _;
use rune::{El, LocalTime, ScrollSpec, col, el, row, text};
use rune_kit::markdown::{Case, Dialect, Highlight};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, Kit};

/// The current recipients of a draft, in the server's precedence order.
fn goes_to(t: &Thread) -> Option<String> {
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    if t.editing.is_some()
        || thread.standup.is_some()
        || (t.draft.text.trim().is_empty() && t.files.is_empty() && t.quoting.is_none())
    {
        return None;
    }
    let tags = mention::visible_tags(t);
    if tags.iter().any(|tag| tag == "all") {
        return Some("Goes to everyone".into());
    }
    let quote = thread
        .posts
        .iter()
        .find(|p| Some(p.id) == t.quoting)
        .map(|p| p.sender.as_str())
        .filter(|sender| *sender != "owner" && *sender != "yardd")
        .filter(|sender| {
            t.nav.as_ref().map_or_else(
                || t.roster.iter().any(|r| r == sender),
                |nav| nav.role_ids().contains(sender),
            )
        });
    let lead = if !tags.is_empty() {
        tags
    } else if let Some(role) = quote {
        vec![role.to_owned()]
    } else {
        thread
            .reply_goes_to
            .as_ref()
            .map(|r| r.lead.clone())
            .unwrap_or_default()
    };
    let waiting: Vec<_> = thread
        .reply_goes_to
        .as_ref()
        .into_iter()
        .flat_map(|r| r.waiting.iter())
        .filter(|role| !lead.contains(role))
        .cloned()
        .collect();
    let names = t
        .nav
        .as_ref()
        .map(|nav| nav.display_names())
        .unwrap_or_default();
    let label = |id: &String| names.get(id).cloned().unwrap_or_else(|| id.clone());
    let first = lead.iter().map(label).collect::<Vec<_>>().join(", ");
    let later = waiting.iter().map(label).collect::<Vec<_>>().join(", ");
    match (first.is_empty(), later.is_empty()) {
        (true, true) => None,
        (false, true) => Some(format!("Goes to {first}")),
        (true, false) => Some(format!("Goes to {later}, who is waiting on you")),
        (false, false) => Some(format!(
            "Goes to {first}, and {later}, who is waiting on you"
        )),
    }
}

/// The line above the reply box that says whom the reply answers, with Clear.
fn quoted(t: &Thread, k: &Kit) -> Option<El> {
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    let post = thread.posts.iter().find(|p| Some(p.id) == t.quoting)?;
    let id = t.id;
    let first = post.text.lines().next().unwrap_or_default();
    let line = format!("Replying to {}: {first}", home::name(&post.sender));
    Some(
        row()
            .key("quoting")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(line)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .fit(k)
                    .key("quoting-line"),
            )
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State| {
                        if let Some(t) = find(st, id) {
                            t.quoting = None;
                        }
                    })
                    .build(k)
                    .key("quoting-clear"),
            ),
    )
}

/// [`draft`] for the reply box, which wants a closure over any borrow of the state.
fn edits(id: u64) -> impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static {
    move |st| {
        let phone = st.device.phone;
        let edit = draft(st, id);
        rich::ensure(edit, phone);
        edit
    }
}

/// The calendar day of `at` in the device's zone, as a number of days.
fn day(at: i64) -> i64 {
    let t: LocalTime = super::super::local(at);
    (at / 1000 + t.offset as i64).div_euclid(86_400)
}

/// A day line: "Wed 2 Dec 2026".
fn day_line(at: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let t = super::super::local(at);
    let stamp = crate::time::format_local(t);
    let date = stamp.rsplit_once(' ').map_or(stamp.as_str(), |(d, _)| d);
    format!("{} {date} {}", DAYS[day(at).rem_euclid(7) as usize], t.year)
}

/// The first part of a long body: up to [`LONG`] bytes, cut at a line end or a link's end.
pub(super) fn cut(body: &str) -> Option<&str> {
    cut_at(body, LONG)
}

/// [`toggle`] for the rest of a long post or a card's detail, which grows downwards: once opened,
/// the posts stop following their foot, the post holds its place, and a short thread keeps the
/// blank over its posts (console-api.md, "Text cut short"). On close the "Show more" keyed `back`
/// is brought into view by the least scroll and takes focus.
fn unfold(
    set: fn(&mut Thread) -> &mut HashSet<u64>,
    id: u64,
    post: u64,
    back: Option<String>,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        toggle(set, id, post)(st);
        let Some(t) = find(st, id) else { return };
        if set(t).contains(&post) {
            t.blank.get_or_insert((t.start - t.top).max(0.0));
            tx.release_stick_bottom("thread-posts");
            tx.keep_on_screen(format!("post-{post}"));
        } else {
            if t.more.is_empty() && t.detail.is_empty() {
                t.blank = None;
            }
            if let Some(more) = &back {
                // The pressed button keeps focus, so asking for focus alone scrolls nothing.
                tx.focus_when_shown(more.clone(), true);
                tx.scroll_into_view(more.clone());
            }
        }
    }
}

/// The marks on a post that holds the find bar's words: each one, the post stepped to drawn as
/// the current one, keyed `mark-<post>-<n>`.
fn marks(t: &Thread, p: &Post, shown: &str) -> Vec<(Vec<std::ops::Range<usize>>, Highlight)> {
    let Some(f) = t.find.as_ref().filter(|f| f.matches.contains(&p.id)) else {
        return Vec::new();
    };
    let current = f.matches.get(f.at) == Some(&p.id);
    let dialect = Dialect::new().html_as_text(true);
    let case = Case::Folded(Fold::default());
    let mut found: Vec<_> = words(&f.words)
        .into_iter()
        .flat_map(|w| rune_kit::markdown::find_with(shown, w, case, dialect))
        .collect();
    found.sort_by_key(|r| r.first().map(|r| r.start));
    found
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let mark = if current {
                Highlight::current()
            } else {
                Highlight::new()
            };
            (r, mark.key(format!("mark-{}-{i}", p.id)))
        })
        .collect()
}

/// The post's text, and whether its tick went after its last word.
fn body(t: &Thread, p: &Post, words: &str, k: &Kit) -> (El, bool) {
    let open = t.more.contains(&p.id);
    let shown = match cut(words) {
        Some(head) if !open => head,
        _ => words,
    };
    let ticket_repo = match &t.read {
        Read::Ready(r) => r.ticket_repo.as_deref(),
        _ => None,
    };
    let known =
        links::Known::of(t.nav.as_ref(), ticket_repo, p.repo.as_deref()).with_skills(&p.skills);
    let shown = links::link(shown, &known);
    let doc = super::super::code::Doc::new(format!("post-{}", p.id));
    let doc = match cut(words) {
        Some(_) if !open => doc.cut_from(words),
        _ => doc,
    };
    let tick = tick::Tick::of(tick::On::Thread(t.id), p);
    let (markdown, ticked) = tick::drawn(
        shown,
        tick.as_ref(),
        image::has_tile(&p.files),
        doc,
        k,
        |shown| links::drawn(shown).highlights(marks(t, p, shown)),
    );
    let mut out = col().w_full().min_w(0.0).gap(4.0).child(
        el().key(format!("body-{}", p.id))
            .w_full()
            .min_w(0.0)
            .on_selection_change(post_actions::selected(at(t, p)))
            .child(crate::ui::theme::select_tree(markdown, k)),
    );
    if cut(words).is_some() {
        out = out.child(
            row().child(
                Button::new(if open { "Show less" } else { "Show more" })
                    .variant(ButtonVariant::Ghost)
                    .on_press(unfold(
                        |t| &mut t.more,
                        t.id,
                        p.id,
                        Some(format!("more-{}", p.id)),
                    ))
                    .build(k)
                    .key(format!("more-{}", p.id)),
            ),
        );
    }
    if let (true, Some(detail)) = (p.alert(), &p.detail) {
        let open = t.detail.contains(&p.id);
        out = out.child(
            row().child(
                super::super::wrapping(
                    (if open {
                        "Hide the detail"
                    } else {
                        "Show the detail"
                    })
                    .to_owned(),
                    k,
                    |b| {
                        b.variant(ButtonVariant::Ghost).on_press(unfold(
                            |t| &mut t.detail,
                            t.id,
                            p.id,
                            None,
                        ))
                    },
                )
                .key(format!("show-detail-{}", p.id)),
            ),
        );
        if open {
            out = out.child(
                text(detail.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_muted)
                    .wrap()
                    .key(format!("detail-{}", p.id)),
            );
        }
    }
    (out, ticked)
}

/// The tick on a folded question card, in place of the plain check: the owner's answer's tick,
/// the same bare check as under a post (`tick.rs`).
pub(in crate::ui) fn tick_mark(t: &Thread, p: &Post, k: &Kit) -> El {
    tick::Tick::new(
        tick::On::Thread(t.id),
        p.id,
        &p.picked_up,
        p.picked_up_by_all,
    )
    .glyph(k)
}

/// One post: the writer's mark, name and time over the text. `first` is true for the first post
/// under a day line, which keeps the smaller space above its header.
fn post(t: &Thread, p: &Post, first: bool, k: &Kit, phone: bool, now: i64) -> El {
    if p.kind == "event" {
        return conversation::event(p, k);
    }
    let extra = super::super::owner_cards::header(t, p, k);
    let (mut said, ticked) = match (&t.read, &p.question) {
        (Read::Ready(thread), Some(q)) => (cards::question(t, thread, p, q, k, phone, now), false),
        _ => {
            let (words, page) = pages::split(p);
            let (said, ticked) = body(t, p, words, k);
            (said.children(page), ticked)
        }
    };
    if p.edited {
        said = said.child(history::mark(t.id, p.id, k, phone));
    }
    if let Some(c) = super::super::owner_cards::controls(t, p, k) {
        said = said.child(c);
    }
    let at = at(t, p);
    if let Some(files) = image::on_post(&t.origin, at, &p.files, k) {
        said = said.child(files);
    }
    if let Some(tick) = tick::Tick::of(tick::On::Thread(t.id), p).filter(|_| !ticked) {
        said = said.child(tick.own_line(k));
    }
    if let Some(chips) = post_actions::chips(at, &p.reactions, k) {
        said = said.child(chips);
    }
    let said = said.children(tick::saids(t, p, k));
    let label = format!(
        "{}: {}",
        home::name(&p.sender),
        p.text.lines().next().unwrap_or_default()
    );
    let recipients = match &t.read {
        Read::Ready(thread) => conversation::recipients(
            &p.for_names,
            &p.fyi,
            thread.direct_role(),
            p.question.is_some() && p.to.as_deref() == Some("owner"),
        ),
        _ => None,
    };
    let label = match &recipients {
        Some(words) => format!("{label}, {words}"),
        None => label,
    };
    let row = conversation::post(p, t.nav.as_ref(), first, extra, recipients, said, k, now);
    let row = post_link::dress(t, p.id, row, k);
    let row = post_actions::wrap(at, label, row, k);
    if t.comment.is_some() {
        let (id, post) = (t.id, p.id);
        row.on_visible(move |st: &mut State, shown: bool, _: &mut Tx| {
            if shown {
                comments::visible(st, id, post);
            }
        })
    } else {
        row
    }
}

/// Post `p` of thread `t`, for its actions.
pub(in crate::ui) fn at(t: &Thread, p: &Post) -> post_actions::At {
    post_actions::At {
        thread: t.id,
        post: p.id,
        entry: false,
        root: t.comment.is_some() || matches!(&t.read, Read::Ready(th) if th.is_root(p.id)),
        direct: false,
    }
}

/// The posts of `shown` that `keep` takes, with a line for each day. Every post has its own
/// header. `above` is the time of the post drawn before these, and is left at the last one's;
/// `headed` is the day of the last post drawn with a header, and is left at that one's. Parts
/// drawn one after another share both.
#[allow(clippy::too_many_arguments)]
pub(super) fn posts(
    t: &Thread,
    shown: &[Post],
    keep: impl Fn(&Post) -> bool,
    above: &mut Option<i64>,
    headed: &mut Option<i64>,
    k: &Kit,
    phone: bool,
    now: i64,
) -> El {
    let mut out = col().w_full().gap(2.0);
    // An answer that chose an option shows on its question's card, not as a post.
    let folded = match &t.read {
        Read::Ready(thread) => cards::folded(thread, shown),
        _ => HashSet::new(),
    };
    // An event has no header, so it does not make the next post's header the day's first: that
    // post keeps the smaller space.
    for p in shown.iter().filter(|p| keep(p) && !folded.contains(&p.id)) {
        let new_day = above.replace(p.at).is_none_or(|at| day(at) != day(p.at));
        let first = *headed != Some(day(p.at));
        if p.kind != "event" {
            *headed = Some(day(p.at));
        }
        if new_day {
            out = out.child(
                row()
                    .key(format!("day-{}", p.id))
                    .w_full()
                    .pt(12.0)
                    .pb(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden())
                    .child(
                        text(day_line(p.at))
                            .font(k.ty.small_medium)
                            .color(k.c.text_muted),
                    )
                    .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden()),
            );
        }
        out = out.child(post(t, p, first, k, phone, now));
    }
    out
}

/// The foot of a window that stops short of the newest post: "Newer posts" adds the next
/// [`WINDOW`], "Newest" goes to the newest.
fn newer(t: &Thread, k: &Kit) -> Option<El> {
    let id = t.id;
    t.last?;
    Some(
        row()
            .w_full()
            .gap(8.0)
            .pt(12.0)
            .child(
                Button::new("Newer posts")
                    .on_press(move |st: &mut State| more_newer(st, id))
                    .build(k)
                    .key("newer-posts"),
            )
            .child(
                Button::new("Newest")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| newest(st, id, tx))
                    .build(k)
                    .key("newest-posts"),
            ),
    )
}

/// Adds the next [`WINDOW`] posts to the foot of a window that stops short of the newest.
fn more_newer(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    let Read::Ready(thread) = &t.read else {
        return;
    };
    let Some(last) = t.last else {
        return;
    };
    let posts = &thread.posts;
    let end = posts
        .iter()
        .rposition(|p| p.id <= last)
        .map_or(0, |i| i + 1)
        + WINDOW;
    t.last = (end < posts.len()).then(|| posts[end - 1].id);
}

/// The first block of the scroll: "About <ticket>: <title>", a link, and the "Continues" and "Continued in" lines.
/// No title and no members: a thread on screen draws no title, and the subscribers are not in
/// this block (console-api.md, The thread's bar; D-734-1).
fn top(thread: Option<&client::Thread>, k: &Kit, phone: bool) -> El {
    let mut out = col().key("thread-top").w_full().gap(4.0).pt(12.0).pb(4.0);
    let Some(thread) = thread else {
        return out;
    };
    let line = |words: String, key: &str| {
        text(words)
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .key(key)
    };
    if let Some(ticket) = &thread.ticket {
        out = out.child(
            match about::words(Some(ticket), thread.ticket_title.as_deref()) {
                Some(words) => {
                    about::link("thread-about".into(), ticket.clone(), words, true, k, phone)
                }
                None => line(format!("About {ticket}."), "thread-about"),
            },
        );
    }
    if let Some(c) = &thread.continues {
        out = out.child(line(format!("Continues {}.", c.title), "thread-continues"));
    }
    for c in &thread.continued_in {
        out = out.child(line(
            format!("Continued in {}.", c.title),
            "thread-continued-in",
        ));
    }
    out
}

/// The reply box's model and effort picker, with the thread's picks. None while the box edits
/// a post: the pick is the thread's, not the edit's.
fn picker(t: &Thread, device: &Device, k: &Kit) -> Option<El> {
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    if t.editing() {
        return None;
    }
    let to = Target::Reply(t.id);
    let picked = |pending: &Option<String>, kept: &Option<String>| {
        pending.clone().or(kept.clone()).filter(|v| v != "auto")
    };
    let offer = match &t.comment {
        Some(c) if thread.id == t.id => model_pick::offer_new(
            &crate::client::topics::NewThread {
                to: Some(crate::client::topics::To::One(c.role.clone())),
                ..Default::default()
            },
            t.nav.as_ref(),
        ),
        _ => model_pick::offer_thread(thread, t.nav.as_ref()),
    };
    model_pick::control(
        to,
        offer,
        &Picked {
            model: picked(&t.pending.model, &thread.model_pick),
            effort: picked(&t.pending.effort, &thread.effort_pick),
        },
        device.picking == Some(to),
        false,
        device.phone,
        k,
    )
}

/// The reply box: two lines growing with its text, and Send. Return sends on a hardware keyboard and
/// makes a new line on a touch one, where Send sends.
pub(super) fn reply(t: &Thread, k: &Kit, device: &Device) -> El {
    let id = t.id;
    let to = Target::Reply(id);
    let editing = t.editing.is_some();
    let (placeholder, label) = match editing {
        true => ("Edit your post".to_owned(), "Edit your post"),
        false => match &t.comment {
            Some(c) => (format!("Comment to {}", home::name(&c.role)), "Comment"),
            None => (bar::placeholder(t, device.phone), "Reply"),
        },
    };
    let field = conversation::field(&t.draft, placeholder, label, k)
        .on_edit(edits(id))
        .on_change(move |st: &mut State, _: &mut Tx| keep_draft(st, id))
        .on_submit(move |st: &mut State, _: &mut Tx| send(st, id))
        .on_input_paste(
            move |st: &mut State, c: &rune::ClipboardContent, tx: &mut Tx| {
                mac_box::paste(st, to, c) || attach::paste(st, to, c, tx)
            },
        );
    let field = match device.phone {
        true => super::super::phone_box::area(field, to, device),
        false => mac_box::area(field, to, 2, device),
    };
    let field = field.build(k).key("reply");
    let mut out = col()
        .key("reply-box")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .on_drop_files(move |st: &mut State, paths, tx| attach::dropped(st, Some(to), paths, tx))
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden());
    if device.unsaved {
        out = out.child(
            text("Could not save to this device: drafts are not kept if the app quits.")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("unsaved"),
        );
    }
    out = out.children(edit::head(t, k));
    if let Some(line) = goes_to(t) {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("reply-goes-to"),
        );
    }
    if !editing && let Some(line) = t.said() {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("send-error"),
        );
    }
    if !editing && let Some(line) = quoted(t, k) {
        out = out.child(line);
    }
    out = out.children(mention::panel(t, k));
    // The draft's files wait with it while the box holds an edit.
    let chips = match editing {
        true => None,
        false => attach::chips(&t.files, to, t.sending, k),
    };
    let empty = t.draft.text.trim().is_empty() && t.files.is_empty();
    // Send sends the reply only: a picked option is answered by its card's own Send answer.
    let ready = match editing {
        true => edit::ready(t),
        false => !t.sending && !t.checking() && !empty,
    };
    if device.phone {
        let mut parts = super::super::phone_box::reply(t, field, chips, ready);
        parts.picker = picker(t, device, k);
        return out.child(conversation::box_view(
            conversation::BoxParts::Phone(parts),
            device,
            k,
        ));
    }
    out = out.children(chips);
    let press = move |st: &mut State| send(st, id);
    let button = match editing {
        true => rune_kit::Button::new("Save")
            .variant(rune_kit::ButtonVariant::Contrast)
            .disabled(!ready)
            .on_press(press)
            .build(k),
        false => super::super::icons::send("Send")
            .disabled(!ready)
            .on_press(press)
            .build(k),
    };
    let button = button.key("send");
    let parts = mac_box::Parts {
        to,
        edit: &t.draft,
        field,
        send: button,
        sending: t.sending,
        attach: !editing,
        picker: picker(t, device, k),
    };
    out.child(conversation::box_view(
        conversation::BoxParts::Mac(parts),
        device,
        k,
    ))
}

/// The complete thread conversation, independent of the screen's header and navigation.
pub(in crate::ui) fn conversation(
    t: &Thread,
    k: &Kit,
    device: &Device,
) -> conversation::Conversation {
    let id = t.id;
    let ready = match &t.read {
        Read::Ready(thread) => Some(&**thread),
        _ => None,
    };
    let mut content = col().w_full().grow(1.0).px(16.0).pb(12.0);
    content = match t.blank {
        Some(blank) => content.pt(blank),
        None => content.justify_end(),
    };
    content = content
        .child(el().key("posts-start").w_full().h(0.0).on_layout(
            move |st: &mut State, [_, y, _, _]: [f32; 4]| {
                if let Some(t) = find(st, id) {
                    t.start = y;
                }
            },
        ))
        .children(t.pull_busy.then(|| {
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("thread-pull-spinner"),
            )
        }))
        .child(top(ready, k, device.phone));
    content = match &t.read {
        Read::Ready(thread) => {
            let shown = window(t, &thread.posts);
            let drawn = match &thread.standup {
                Some(s) => standup::view(t, thread, s, shown, k, device.phone, (device.now)()),
                None => posts(
                    t,
                    shown,
                    |_| true,
                    &mut None,
                    &mut None,
                    k,
                    device.phone,
                    (device.now)(),
                ),
            };
            content
                .child(drawn)
                .children(newer(t, k))
                .children(conversation::activity(thread, (device.now)(), k))
        }
        Read::Loading => content.child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .pt(12.0)
                .key("thread-loading"),
        ),
        Read::Failed => content.child(
            col()
                .pt(12.0)
                .gap(8.0)
                .child(
                    text("Could not read this thread")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("thread-error"),
                )
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(move |st: &mut State| refresh(st, id))
                            .build(k)
                            .key("thread-try-again"),
                    ),
                ),
        ),
    };
    let scroll = Rc::clone(&t.scroll);
    let laid = drawn(t);
    let list = col()
        .key("thread-posts")
        .w_full()
        .h_full()
        .scroll(ScrollSpec::stick_bottom())
        .always_bounce_y(true)
        .keyboard_dismiss_mode(rune::KeyboardDismissMode::OnDrag)
        .scroll_anchor()
        .on_layout(move |st: &mut State, [_, y, _, _]: [f32; 4]| {
            if let Some(t) = find(st, id) {
                t.top = y;
            }
        })
        .on_scroll_offset(move |at: ScrollPos| scroll.set((at, laid)))
        .on_scroll_tail_gap(AWAY, move |st: &mut State, far| away(st, id, far))
        .child(content);
    let newest_id = ready.and_then(|th| th.posts.last()).map_or(0, |p| p.id);
    let mut middle = el()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(super::super::card::follow(list, device));
    if t.away && newest_id > t.seen {
        middle = middle.child(
            row()
                .pin(Some(0.0), None, Some(0.0), Some(12.0))
                .child(el().grow(1.0))
                .child(
                    Button::new("New messages")
                        .on_press(move |st: &mut State, tx: &mut Tx| newest(st, id, tx))
                        .build(k)
                        .key("new-messages"),
                )
                .child(el().grow(1.0)),
        );
    }
    conversation::Conversation::new(middle, reply(t, k, device)).controls(finder::bar(t, k))
}

pub(crate) fn view(t: &Thread, k: &Kit, back: bool, device: &Device) -> El {
    let ready = match &t.read {
        Read::Ready(thread) => Some(&**thread),
        _ => None,
    };
    conversation::Conversation::thread(t, k, device).mount(
        col()
            .key("thread")
            .w_full()
            .h_full()
            // Escape closes the thread as its bar's Close does. A menu, a list or an edit that is
            // open takes Escape first (console-api.md, The thread beside its channel, Closing).
            .on_escape(|st: &mut State, _: &mut Tx| crate::ui::places::close_thread(st))
            .child(bar::bar(
                t,
                ready,
                back,
                device.pane[0] >= crate::ui::WIDE,
                k,
                device,
            )),
    )
}
