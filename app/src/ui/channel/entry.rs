//! One entry of a channel's list: the thread's starter, its root, the line of replies, and the
//! foot the dwell watches (t-833), with the day line and the times they use.

use std::collections::HashSet;

use rune::{Cursor, El, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextRole};

use super::unread::read_one;
use super::{find, home, mark};
use crate::client::nav::Nav;
use crate::client::thread::Post;
use crate::client::topics::Row;
use crate::ui::post_actions::At;
use crate::ui::thread::tick::{On, Tick};
use crate::ui::{Fit as _, State, about};

/// "2 Dec", the day of `at` in the device's zone.
pub(super) fn day(at: i64) -> String {
    crate::ui::when(at)
        .rsplit_once(' ')
        .map_or_else(String::new, |(d, _)| d.to_owned())
}

/// "14:05".
#[cfg(test)]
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
        nav.and_then(|n| n.drawn(who)),
        who,
        size,
        false,
        k,
    )
}

/// The unread sign of post `id`, a dot with no number.
fn sign(id: u64, k: &Kit) -> El {
    el().key(format!("new-{id}"))
        .w(6.0)
        .h(6.0)
        .radius(3.0)
        .fill(k.c.text_base)
}

/// The sign alone, for a post with no reply that holds the owner's unread mark.
pub(super) fn marked_sign(id: u64, k: &Kit) -> El {
    row().child(sign(id, k).label("Unread"))
}

/// The reply bubble opens the thread; an actionable or marked root has one even without replies.
fn replies(r: &Row, nav: Option<&Nav>, k: &Kit, phone: bool, now: i64) -> Option<El> {
    if r.replies == 0 && !r.needs_you() && !r.marked {
        return None;
    }
    let new = if r.replies == 0 {
        r.marked
    } else {
        r.new_replies()
    };
    let words = match r.replies {
        0 => "Open thread".to_owned(),
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    let time = crate::time::row(r.last_at, now, crate::ui::local);
    let label = if r.replies == 0 {
        format!("{words}{}", if new { ", Unread" } else { "" })
    } else {
        format!(
            "{words}, Last reply {}{}",
            time,
            if new { ", Unread" } else { "" }
        )
    };
    let id = r.id;
    let title = r.title.clone();
    let mut line = row()
        .key(format!("reply-bubble-{id}"))
        .min_w(0.0)
        .shrink()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .px(10.0)
        .py(4.0)
        .border(1.0, k.c.border_muted)
        .radius(100.0)
        .hover(k.c.hover);
    let mut marked: Vec<&String> = r.subscribers.iter().collect();
    marked.sort_by_cached_key(|who| home::name(who).to_lowercase());
    if r.replies > 0 {
        for who in marked.iter().take(3) {
            line = line.child(mark_of(nav, who, 16.0, k).a11y_hidden());
        }
        if marked.len() > 3 {
            line = line.child(
                text(format!("+{}", marked.len() - 3))
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .wrap()
                    .min_w(0.0)
                    .shrink(),
            );
        }
    }
    line = line.child(
        text(words)
            .font(if new { k.ty.small_medium } else { k.ty.small })
            .color(k.role_color(TextRole::Link))
            .wrap()
            .min_w(0.0)
            .shrink(),
    );
    if r.replies > 0 {
        line = line.child(
            text(format!("Last reply {time}"))
                .font(if new { k.ty.small_medium } else { k.ty.small })
                .color(k.c.text_faint)
                .wrap()
                .min_w(0.0)
                .shrink(),
        );
    }
    if new {
        line = line.child(sign(r.id, k).a11y_hidden());
    }
    let press = row()
        .key(format!("replies-{id}"))
        .min_w(0.0)
        .shrink()
        .items_start()
        .cursor(Cursor::Pointer)
        .role("button")
        .label(label)
        .focusable(true)
        .on_press(move |st: &mut State| {
            if let Some(origin) = st.kept() {
                read_one(st, id);
                crate::ui::thread::open(st, origin, id, title.clone());
            }
        })
        .child(line);
    let press = if phone { press.min_h(44.0) } else { press };
    Some(row().w_full().min_w(0.0).child(press))
}

/// One thread: who wrote the text it shows (who started it, but on a stand-up), with the
/// "needs you" tag, the time, the root's text with "Show
/// more" when it was cut, the root's files as a post draws them, and the line of replies. A
/// press on the reply bubble opens the thread. `whole` is the root's entry in the channel's opened roots. With
/// `thumbs`, as in a channel's list, the root's pictures are small squares.
#[allow(clippy::too_many_arguments)]
pub(super) fn entry(
    r: &Row,
    whole: Option<&Option<Post>>,
    origin: &str,
    nav: Option<&Nav>,
    k: &Kit,
    phone: bool,
    thumbs: bool,
    open: &HashSet<u64>,
    direct: Option<&str>,
    now: i64,
) -> El {
    entry_with(
        r, whole, origin, nav, k, phone, thumbs, open, direct, None, now,
    )
}

/// "Show more" on a cut root reads the thread and draws its whole root, with "Show less" at its
/// foot; "Show less" cuts it again and gives "Show more" focus (console-api.md, "Text cut
/// short"). The console's entry does the same with its 600-byte cut.
fn toggle_whole(id: u64) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        let Some(c) = find(st) else { return };
        if c.whole.remove(&id).is_some() {
            if c.whole.is_empty() {
                c.blank = None;
            }
            // Holding the entry across the close lets a list left at its foot follow it again.
            tx.keep_on_screen(format!("entry-{id}"));
            tx.focus_when_shown(format!("more-{id}"), true);
            tx.scroll_into_view(format!("more-{id}"));
            return;
        }
        c.whole.insert(id, None);
        let origin = c.origin.clone();
        let named = c
            .rows
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.text_post());
        let started = crate::ui::run(
            st,
            move |fetch| crate::client::thread::get(fetch, &origin, id),
            move |st, answer, tx| {
                let root = answer.ok().and_then(|t| t.entry_post(named));
                let Some(c) = find(st) else { return };
                if !c.whole.contains_key(&id) {
                    return;
                }
                match root {
                    Some(p) => {
                        c.whole.insert(id, Some(p));
                        // The post grows downwards: the list stops following its foot, and a
                        // short list keeps the blank over its rows.
                        let top = c.view.map_or(c.start, |v| v[1]);
                        c.blank.get_or_insert((c.start - top).max(0.0));
                        tx.release_stick_bottom("channel-list");
                    }
                    None => {
                        c.whole.remove(&id);
                        crate::ui::attach::notice(st, "Could not read the whole post", tx);
                    }
                }
            },
        );
        if !started && let Some(c) = find(st) {
            c.whole.remove(&id);
        }
    }
}

/// The server cuts on a character boundary. Keep an unfinished link's words, but not its target;
/// otherwise back up a partial final word, keeping a single long word and Markdown markers.
fn cut_for_drawing(src: &str) -> String {
    if let Some(label) = crate::ui::link_cut::unfinished_label(src) {
        return label;
    }
    if crate::ui::link_cut::unfinished_url(src).is_some() {
        return format!("{}…", src.trim_end());
    }
    let end = if src.chars().last().is_some_and(char::is_alphanumeric) {
        let prefix = src
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or("", |(i, _)| &src[..i]);
        prefix
            .split_whitespace()
            .rev()
            .find(|word| word.chars().any(char::is_alphanumeric))
            .map_or(src.len(), |word| prefix.rfind(word).unwrap() + word.len())
    } else {
        src.len()
    };
    format!("{}…", src[..end].trim_end())
}

/// [`entry`] with the root drawn as `root` when given, with whether its tick is in it. Otherwise both the supplied excerpt and
/// the loaded root use the thread's Markdown renderer; only the drawn excerpt is shortened.
#[allow(clippy::too_many_arguments)]
pub(super) fn entry_with(
    r: &Row,
    whole: Option<&Option<Post>>,
    origin: &str,
    nav: Option<&Nav>,
    k: &Kit,
    phone: bool,
    thumbs: bool,
    open: &HashSet<u64>,
    direct: Option<&str>,
    root: Option<(El, bool)>,
    now: i64,
) -> El {
    let from = r.text_sender().to_owned();
    let mut head = row().gap(8.0).center_y().child(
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
                .child(
                    text("needs you")
                        .font(k.ty.small_medium)
                        .color(k.c.warning.fg),
                ),
        );
    }
    let recipients = crate::ui::conversation::recipients(
        &r.for_names,
        &r.fyi,
        direct,
        r.kind == "question" && r.needs_you(),
    );
    head = head
        .child(
            text(crate::time::row(r.text_at(), now, crate::ui::local))
                .font(k.ty.small)
                .color(k.c.text_faint),
        )
        .children(
            recipients
                .clone()
                .map(|words| crate::ui::conversation::recipient_text(words, k)),
        )
        .flex_wrap();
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
    let at = At {
        thread: r.id,
        post: r.id,
        entry: true,
        root: false,
        direct: false,
    };
    // The owner's root carries its tick; a stand-up's entry has none, and neither does one a
    // server gave no pick-ups for.
    let tick = r
        .root_picked_up
        .as_deref()
        .filter(|_| r.from.as_deref() == Some("owner") && r.standup.is_none())
        .map(|picked| Tick::new(On::Channel, r.id, picked, r.root_picked_up_by_all));
    let image = crate::ui::image::has_tile(&r.root_files);
    let draw = match thumbs {
        true => crate::ui::image::thumb::on_entry,
        false => crate::ui::image::on_post,
    };
    let files = draw(origin, at, &r.root_files, k);
    let opened = whole.and_then(Option::as_ref);
    let (root, ticked) = root.unwrap_or_else(|| match opened {
        // The whole root is the post as the thread draws it: Markdown, with its links.
        Some(p) => super::direct::markdown(p, tick.as_ref(), image, at, nav, k),
        None => {
            let excerpt = if r.root_more {
                cut_for_drawing(&r.root_text)
            } else {
                r.root_text.clone()
            };
            // A cut excerpt's tick follows its "…", above any image.
            let below = image && !r.root_more;
            super::direct::markdown_text(
                &excerpt,
                // The list's read names no skills: they show once the thread is opened.
                (None, &[]),
                tick.as_ref(),
                below,
                at,
                r.root_more,
                nav,
                k,
            )
        }
    });
    // A tick with no word to follow is the entry's lowest part, under its files; after a cut
    // text's "…" it stands right under that text, above "Show more" and the files.
    let own = tick.as_ref().filter(|_| !ticked);
    let cut = r.root_more && opened.is_none();
    let (after_cut, own) = if cut { (own, None) } else { (None, own) };
    let lone = alone && own.is_none();
    let root_is_foot = lone && !r.root_more && !r.root_edited && files.is_none();
    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(head)
        .children(
            about::words(r.ticket.as_deref(), r.ticket_title.as_deref())
                .zip(r.ticket.clone())
                .map(|(words, ticket)| {
                    about::link(format!("about-{}", r.id), ticket, words, false, k, phone)
                }),
        )
        .child(if root_is_foot { foot(root) } else { root })
        .children(after_cut.map(|tick| tick.own_line(k)));
    if r.root_edited {
        let mark = crate::ui::thread::history::mark(r.id, r.id, k, phone);
        // Under the text, so it is the foot of an entry that draws nothing lower.
        let lowest = lone && !r.root_more && files.is_none();
        body = body.child(if lowest { foot(mark) } else { mark });
    }
    if r.root_more {
        let more = Button::new(if opened.is_some() {
            "Show less"
        } else {
            "Show more"
        })
        .variant(ButtonVariant::Ghost)
        .on_press(toggle_whole(r.id))
        .build(k)
        .key(format!("more-{}", r.id))
        .expanded(opened.is_some());
        body = body.child(row().child(if lone { foot(more) } else { more }));
    }
    if let Some(files) = files {
        body = body.child(if lone && !r.root_more {
            foot(files)
        } else {
            files
        });
    }
    if let Some(tick) = own {
        let line = tick.own_line(k);
        body = body.child(if alone { foot(line) } else { line });
    }
    let at = At {
        thread: r.id,
        post: r.id,
        entry: true,
        root: false,
        direct: false,
    };
    if let Some(chips) = crate::ui::post_actions::chips(at, &r.reactions, k) {
        body = body.child(chips);
    }
    body = body.children(tick.and_then(|t| t.said(open, k)));
    if let Some(line) = replies(r, nav, k, phone, now) {
        body = body.child(line);
    }
    if let Some(line) = crate::ui::conversation::row_activity(&r.activity, &r.role_machines, now) {
        body = body.child(text(line).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    let has_bubble = r.replies > 0 || r.needs_you() || r.marked;
    let entry = row()
        .key(format!("entry-{id}"))
        .w_full()
        .px(16.0)
        .pt(8.0)
        .pb(if phone && has_bubble { 0.0 } else { 8.0 })
        .gap(10.0)
        .on_layout(move |st: &mut State, rect: [f32; 4]| {
            if let Some(c) = find(st) {
                c.rects.insert(id, rect);
            }
        })
        .child(crate::ui::image::face::button(
            mark_of(nav, &from, 28.0, k),
            &from,
            nav.and_then(|n| n.drawn(&from)),
            28.0,
        ))
        .child(body);
    let entry = if !phone && !has_bubble {
        entry
            .role("group")
            .label(format!("Post by {}", home::name(&from)))
            .focusable(true)
    } else {
        entry
    };
    let label = recipients.map_or_else(|| r.title.clone(), |words| format!("{}, {words}", r.title));
    crate::ui::post_actions::wrap(at, label, entry, k)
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::super::tests::{EVAL, channel, opened};
    use crate::fixtures::Fake;
    use crate::ui::{Screen, State};
    use crate::ui_tests::{MAC, PHONE, element, texts, until};

    /// The eval channel holding thread 500, its root cut to "The start", whose thread's root
    /// reads "The start and the rest".
    fn cut_root() -> Runtime<State> {
        cut_root_whole("The start and the rest")
    }

    fn cut_root_whole(whole: &str) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["root_text"] = "The start".into();
        row["root_more"] = true.into();
        row["replies"] = 0.into();
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let mut thread: Value =
            serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
        thread["id"] = 500.into();
        thread["posts"][0]["text"] = whole.into();
        fake.serve("/api/topics/500", thread.to_string());
        opened(&fake, PHONE, "channel-eval")
    }

    #[test]
    fn owners_channel_root_shows_sent_tick() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["from"] = "owner".into();
        row["root_text"] = "A short owner post".into();
        row["root_more"] = false.into();
        row["root_files"] = json!([]);
        row["root_picked_up"] = json!([]);
        row["root_picked_up_by_all"] = false.into();
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let rt = opened(&fake, PHONE, "channel-eval");
        assert!(
            element(&rt, "entry-500").is_some(),
            "the owner post is displayed"
        );
        assert!(
            crate::ui_tests::on_screen(&rt)
                .iter()
                .any(|e| e.accessible_name.as_deref() == Some("Sent")),
            "the displayed owner root must carry a tick labelled Sent"
        );
    }

    type Change<'a> = &'a dyn Fn(&mut Value);

    /// The eval channel's read of these rows: each the fixture's first row, as an owner's short
    /// post with no pick-up, then changed by its function.
    fn serve_rows(fake: &Fake, rows: &[(u64, Change)]) {
        let rows: Vec<Value> = rows
            .iter()
            .map(|(id, change)| {
                let mut row: Value = serde_json::from_str::<Value>(
                    crate::fixtures::topics::THREADS,
                )
                .unwrap()["topics"][0]
                    .clone();
                row["id"] = (*id).into();
                row["from"] = "owner".into();
                row["root_text"] = "A short owner post".into();
                row["root_more"] = false.into();
                row["root_files"] = json!([]);
                row["root_picked_up"] = json!([]);
                row["root_picked_up_by_all"] = false.into();
                change(&mut row);
                row
            })
            .collect();
        let body = json!({ "topics": rows }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
    }

    #[test]
    fn narrow_channel_tick_stays_with_last_word() {
        let fake = Arc::new(Fake::console());
        serve_rows(
            &fake,
            &[(801, &|row| {
                row["root_text"] = "A third text that is rather long so that it has to wrap onto more than one line in the channel list to see how it does".into();
            })],
        );
        let rt = opened(&fake, (320.0, 568.0), "channel-eval");
        let body = element(&rt, "body-801").unwrap().rect;
        let tick = element(&rt, "tick-801").unwrap().rect;
        assert!(
            tick[0] > body[0] + 10.0,
            "tick alone at start of line: body {body:?}, tick {tick:?}"
        );
    }

    fn picked(row: &mut Value) {
        row["root_picked_up"] = json!([{"role": "design", "at": OPENED}]);
        row["root_picked_up_by_all"] = true.into();
    }

    fn label_of(rt: &Runtime<State>, key: &str) -> Option<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .and_then(|e| e.label)
    }

    /// The colour the drawing gives the tick's ink.
    fn ink(rt: &mut Runtime<State>, key: &str) -> String {
        let drawing = crate::ui_tests::drawing(rt);
        let at = format!("{key} ");
        let line = drawing
            .lines()
            .find(|l| l.starts_with(&at))
            .unwrap_or_default();
        let ink = line.split_whitespace().find(|w| w.starts_with("ink="));
        ink.unwrap_or_else(|| panic!("no ink for {key} in {drawing}"))
            .to_owned()
    }

    /// Whether the tick `key` stands inside the text of `body`, or below it.
    fn inside(rt: &Runtime<State>, key: &str, body: &str) -> bool {
        let tick = element(rt, key).unwrap().rect;
        let body = element(rt, body).unwrap().rect;
        tick[1] + tick[3] <= body[1] + body[3] + 0.5
    }

    #[test]
    fn a_channel_entry_of_the_owners_shows_grey_then_blue_and_no_other_entry_has_a_tick() {
        let fake = Arc::new(Fake::console());
        serve_rows(
            &fake,
            &[
                (801, &|_| {}),
                (802, &picked),
                (803, &|row| row["from"] = "flywheel".into()),
                // A server without the fields.
                (804, &|row| {
                    let row = row.as_object_mut().unwrap();
                    row.remove("root_picked_up");
                    row.remove("root_picked_up_by_all");
                }),
                (805, &|row| row["standup"] = json!({"post": 806})),
            ],
        );
        let mut rt = opened(&fake, MAC, "channel-eval");
        assert_eq!(label_of(&rt, "tick-801").as_deref(), Some("Sent"));
        assert_eq!(
            label_of(&rt, "tick-802"),
            Some(format!("Picked up by Design, {}", super::hm(OPENED)))
        );
        assert!(inside(&rt, "tick-801", "body-801"));
        assert_ne!(ink(&mut rt, "tick-801"), ink(&mut rt, "tick-802"));
        for id in [803, 804, 805] {
            assert!(element(&rt, &format!("entry-{id}")).is_some(), "{id}");
            assert!(element(&rt, &format!("tick-{id}")).is_none(), "{id}");
        }
    }

    #[test]
    fn an_entrys_tick_follows_a_code_block_and_an_image_on_a_line_of_its_own() {
        let image: Value = serde_json::from_str::<Value>(include_str!(
            "../../../../yard/console/fixtures/direct/coordinator.json"
        ))
        .unwrap()["topics"][0]["root_files"]
            .clone();
        let fake = Arc::new(Fake::console());
        serve_rows(
            &fake,
            &[
                (801, &|row| {
                    row["root_text"] = "Run this:\n\n```\ncargo test\n```".into()
                }),
                (802, &|row| row["root_files"] = image.clone()),
                // Cut inside a code block.
                (803, &|row| {
                    row["root_text"] = "Run this:\n\n```\ncargo test".into();
                    row["root_more"] = true.into();
                    row["root_files"] = image.clone();
                }),
            ],
        );
        let rt = opened(&fake, MAC, "channel-eval");
        assert!(!inside(&rt, "tick-801", "body-801"));
        assert!(!inside(&rt, "tick-802", "body-802"));
        let file = format!("file-{}", image[0]["id"]);
        let file = element(&rt, &file).unwrap().rect;
        assert!(element(&rt, "tick-802").unwrap().rect[1] >= file[1] + file[3]);
        // The cut text's tick stands under its block, above "Show more" and the image.
        assert!(!inside(&rt, "tick-803", "body-803"));
        let tick = element(&rt, "tick-803").unwrap().rect;
        let more = element(&rt, "more-803").unwrap().rect;
        assert!(tick[1] + tick[3] <= more[1] + 0.5, "{tick:?} {more:?}");
    }

    #[test]
    fn a_cut_entrys_tick_follows_the_cut_text_and_then_the_whole_text() {
        let image: Value = serde_json::from_str::<Value>(include_str!(
            "../../../../yard/console/fixtures/direct/coordinator.json"
        ))
        .unwrap()["topics"][0]["root_files"]
            .clone();
        for files in [Value::Null, image] {
            let fake = Arc::new(Fake::console());
            serve_rows(
                &fake,
                &[(801, &|row| {
                    row["root_text"] = "The start".into();
                    row["root_more"] = true.into();
                    if !files.is_null() {
                        row["root_files"] = files.clone();
                    }
                })],
            );
            let mut thread: Value =
                serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
            thread["id"] = 801.into();
            thread["posts"][0]["id"] = 801.into();
            thread["posts"][0]["text"] = "The start\n\nand a second paragraph".into();
            fake.serve("/api/topics/801", thread.to_string());
            let mut rt = opened(&fake, PHONE, "channel-eval");
            assert!(
                texts(&rt).iter().any(|w| w.starts_with("The…")),
                "{:?}",
                texts(&rt)
            );
            assert!(inside(&rt, "tick-801", "body-801"));
            // How far down its body the tick stands.
            let down = |rt: &Runtime<State>| {
                element(rt, "tick-801").unwrap().rect[1] - element(rt, "body-801").unwrap().rect[1]
            };
            let cut = down(&rt);
            rt.click("more-801");
            until(&mut rt, |st| {
                st.screens.iter().any(|(_, s)| {
                    matches!(s, Screen::Channel(c) if c.whole.get(&801).is_some_and(Option::is_some))
                })
            });
            rt.frame(1.0 / 60.0);
            if files.is_null() {
                // The tick ends the second paragraph.
                assert!(inside(&rt, "tick-801", "body-801"));
                assert!(down(&rt) > cut);
            } else {
                // The whole text ends above the image, and the tick follows the image.
                assert!(!inside(&rt, "tick-801", "body-801"));
                let file = format!("file-{}", files[0]["id"]);
                let file = element(&rt, &file).unwrap().rect;
                assert!(element(&rt, "tick-801").unwrap().rect[1] >= file[1] + file[3]);
            }
        }
    }

    #[test]
    fn a_list_refresh_turns_an_entrys_tick_blue_and_a_long_press_shows_its_words() {
        use rune::TouchPhase;
        let fake = Arc::new(Fake::console());
        serve_rows(&fake, &[(801, &|_| {})]);
        let mut rt = opened(&fake, PHONE, "channel-eval");
        let grey = ink(&mut rt, "tick-801");
        serve_rows(&fake, &[(801, &picked)]);
        rt.update(|st, _| {
            crate::ui::channel::tick(st);
        });
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c)
                    if c.rows.iter().any(|r| r.root_picked_up_by_all))
            })
        });
        rt.frame(1.0 / 60.0);
        assert_ne!(ink(&mut rt, "tick-801"), grey);
        let [x, y, w, h] = element(&rt, "tick-801").unwrap().rect;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.touch(1, TouchPhase::Started, x, y, 0.0);
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, TouchPhase::Ended, x, y, 0.75);
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        let said = format!("Picked up by Design, {}", super::hm(OPENED));
        assert!(words.contains(&said), "{words:?}");
        assert!(!words.contains(&"Copy text".to_owned()), "{words:?}");
    }

    #[test]
    fn reply_bubble_has_a_phone_target_and_an_accessible_name() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["replies"] = 2.into();
        row["unread"] = true.into();
        row["last_at"] = (crate::ui_tests::NOW - 86_400_000).into();
        let expected = "2 replies, Last reply Tue 12:00, Unread";
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let rt = opened(&fake, PHONE, "channel-eval");
        let target = element(&rt, "replies-500").unwrap();
        let bubble = element(&rt, "reply-bubble-500").unwrap();
        assert_eq!(target.role, "button");
        assert_eq!(target.accessible_name.as_deref(), Some(expected));
        assert!(texts(&rt).contains(&"Last reply Tue 12:00".to_owned()));
        assert!(target.rect[3] >= 44.0, "{:?}", target.rect);
        assert!(
            bubble.rect[3] < target.rect[3],
            "{:?} {:?}",
            bubble.rect,
            target.rect
        );
    }

    #[test]
    fn reply_bubble_wraps_inside_a_narrow_phone_at_maximum_text_size() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["replies"] = 2.into();
        row["root_more"] = false.into();
        row["root_text"] = "Short".into();
        row["root_files"] = json!([]);
        row["owes"] = json!([]);
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let mut rt = opened(&fake, (320.0, 844.0), "channel-eval");
        rt.update(|st, _| st.device.phone = true);
        rt.set_system_text_scale(3.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let bubble = element(&rt, "reply-bubble-500").unwrap().rect;
        let entry = element(&rt, "entry-500").unwrap().rect;
        assert!(
            bubble[0] + bubble[2] <= entry[0] + entry[2] - 15.0,
            "{bubble:?} {entry:?}"
        );
        let last = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|t| t.starts_with("Last reply "))
            })
            .unwrap();
        assert!(
            last.rect[0] >= bubble[0] && last.rect[0] + last.rect[2] <= bubble[0] + bubble[2] - 1.0,
            "{:?} {bubble:?}",
            last.rect
        );
        assert!(last.rect[3] > 36.0, "the time wraps: {:?}", last.rect);
    }

    #[test]
    fn keyboard_reaches_the_reply_bubble_and_opens_it() {
        use rune::Key;
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        rt.set_full_keyboard_access(true);
        let mut reached = false;
        for _ in 0..80 {
            crate::ui_tests::press(&mut rt, Key::Tab);
            if element(&rt, "replies-80").is_some_and(|e| e.focused) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab did not reach the bubble");
        crate::ui_tests::press(&mut rt, Key::Text(" ".into()));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 80),
        );
    }

    #[test]
    fn keyboard_reaches_actions_on_an_entry_with_no_replies() {
        use rune::Key;
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["replies"] = 0.into();
        row["owes"] = json!([]);
        row["marked"] = false.into();
        row["unread"] = false.into();
        row["root_more"] = false.into();
        row["root_text"] = "A short post".into();
        row["from"] = "owner".into();
        row["root_files"] = json!([]);
        row["reactions"] = json!([]);
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let mut rt = opened(&fake, MAC, "channel-eval");
        rt.set_full_keyboard_access(true);
        assert!(!crate::ui_tests::has(&rt, "replies-500"));
        assert!(!crate::ui_tests::has(&rt, "more-500"));
        let mut reached = false;
        for _ in 0..80 {
            crate::ui_tests::press(&mut rt, Key::Tab);
            if element(&rt, "entry-500").is_some_and(|e| e.focused) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab did not reach the plain entry");
        assert_eq!(element(&rt, "entry-500").unwrap().role, "group");
        crate::ui_tests::press(&mut rt, Key::Text(" ".into()));
        assert!(
            crate::ui_tests::has(&rt, "channel-eval"),
            "entry space does not open the thread"
        );
        let mut reached_reply = false;
        for _ in 0..80 {
            crate::ui_tests::press(&mut rt, Key::Tab);
            if element(&rt, "acts-entry-500-reply").is_some_and(|e| e.focused) {
                reached_reply = true;
                break;
            }
        }
        assert!(reached_reply, "Tab did not reach the entry's Reply action");
    }

    #[test]
    fn no_reply_bubble_is_reserved_for_needs_you_or_a_mark() {
        for (owes, marked, expected) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
        ] {
            let fake = Arc::new(Fake::console());
            let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
                .unwrap()["topics"][0]
                .clone();
            row["id"] = 500.into();
            row["replies"] = 0.into();
            row["owes"] = if owes { json!(["owner"]) } else { json!([]) };
            row["marked"] = marked.into();
            row["unread"] = (marked || owes).into();
            let body = json!({ "topics": [row] }).to_string();
            fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
            let rt = opened(&fake, PHONE, "channel-eval");
            assert_eq!(crate::ui_tests::has(&rt, "replies-500"), expected);
            assert_eq!(crate::ui_tests::has(&rt, "new-500"), marked);
            if expected {
                let label = element(&rt, "replies-500")
                    .unwrap()
                    .label
                    .unwrap_or_default();
                assert_eq!(label.contains("Unread"), marked, "{label}");
            }
        }
    }

    #[test]
    fn a_reply_line_draws_the_owners_mark_when_only_the_owner_replied() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["from"] = "flywheel".into();
        row["replies"] = 1.into();
        row["repliers"] = json!([]);
        row["subscribers"] = json!(["flywheel", "owner"]);
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let rt = opened(&fake, PHONE, "channel-eval");
        assert!(crate::ui_tests::has(&rt, "replies-500"), "no reply line");
        // The owner did not start the thread, so only the reply line can draw this mark.
        assert!(crate::ui_tests::has(&rt, "mark-owner"), "{:?}", texts(&rt));
    }

    #[test]
    fn a_reply_line_draws_the_first_three_subscribers_by_name_then_the_rest() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["from"] = "coordinator".into();
        row["replies"] = 1.into();
        row["repliers"] = json!(["zed"]);
        row["subscribers"] = json!(["zed", "owner", "flywheel", "design", "review"]);
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let rt = opened(&fake, PHONE, "channel-eval");
        // Design, Flywheel, Review, You, Zed: the first three by name, then the other two.
        let x = |role: &str| element(&rt, &format!("mark-{role}")).map(|e| e.rect[0]);
        let (design, flywheel, review) = (x("design"), x("flywheel"), x("review"));
        assert!(
            design.is_some() && design < flywheel && flywheel < review,
            "{:?}",
            texts(&rt)
        );
        assert_eq!((x("owner"), x("zed")), (None, None));
        assert!(texts(&rt).iter().any(|w| w == "+2"), "{:?}", texts(&rt));
        let word_x = |words: &str| {
            crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| e.text.as_deref() == Some(words))
                .map(|e| e.rect[0])
        };
        assert!(review < word_x("+2") && word_x("+2") < word_x("1 reply"));
        let last = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Last reply "))
            })
            .map(|e| e.rect[0]);
        assert!(word_x("1 reply") < last, "reply count precedes the time");
    }

    #[test]
    fn a_reply_line_orders_marks_by_the_display_name_not_the_id() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["zed"] =
            json!({"mark": {"glyph": "key", "colour": "green"}, "picture": null, "name": "Abe"});
        nav["roles"]["design"]["name"] = "Yves".into();
        fake.serve("/api/nav", nav.to_string());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["from"] = "coordinator".into();
        row["replies"] = 1.into();
        row["subscribers"] = json!(["design", "flywheel", "owner", "review", "zed"]);
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let rt = opened(&fake, PHONE, "channel-eval");
        // Abe (zed), Flywheel, Review, You, Yves (design): by id, design would lead and zed be cut.
        let x = |role: &str| element(&rt, &format!("mark-{role}")).map(|e| e.rect[0]);
        let (zed, flywheel, review) = (x("zed"), x("flywheel"), x("review"));
        assert!(
            zed.is_some() && zed < flywheel && flywheel < review,
            "{:?}",
            texts(&rt)
        );
        assert_eq!((x("owner"), x("design")), (None, None));
        assert!(texts(&rt).iter().any(|w| w == "+2"), "{:?}", texts(&rt));
    }

    #[test]
    fn cut_and_fitting_entries_draw_markdown_and_open_links() {
        use rune::rune_a11y::Action;
        for cut in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
                .unwrap()["topics"][0]
                .clone();
            row["id"] = 500.into();
            row["root_text"] = "## Heading\n\n- **bold** [ticket](yard-ticket:t-844)\n\n".into();
            row["root_more"] = cut.into();
            fake.serve(
                EVAL,
                crate::fixtures::topics::page(&json!({ "topics": [row] }).to_string(), "work=eval"),
            );
            let mut rt = opened(&fake, PHONE, "channel-eval");
            let words = texts(&rt);
            assert!(words.iter().any(|w| w.contains("Heading")), "{words:?}");
            assert!(words.iter().any(|w| w.contains("bold")), "{words:?}");
            assert!(
                !words.iter().any(|w| w.contains("**")
                    || w.contains("##")
                    || w.contains("](")
                    || w.starts_with("- ")),
                "{words:?}"
            );
            let start = std::time::Instant::now();
            while rt.accessibility_action_by_role("link", "ticket", Action::Click, None) != Ok(true)
            {
                assert!(start.elapsed().as_secs() < 10, "no link: {words:?}");
                rt.frame(1.0 / 60.0);
            }
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-844"),
            );
        }
    }

    #[test]
    fn cut_markers_words_and_multibyte_neighbours_render_without_panicking() {
        for excerpt in ["A **", "A partial", "café él"] {
            let fake = Arc::new(Fake::console());
            let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
                .unwrap()["topics"][0]
                .clone();
            row["id"] = 500.into();
            row["root_text"] = excerpt.into();
            row["root_more"] = true.into();
            fake.serve(
                EVAL,
                crate::fixtures::topics::page(&json!({ "topics": [row] }).to_string(), "work=eval"),
            );
            let rt = opened(&fake, PHONE, "channel-eval");
            assert!(!texts(&rt).is_empty());
        }
    }

    #[test]
    fn excerpts_end_safely_at_words_and_markers() {
        assert_eq!(
            super::cut_for_drawing("## Title\n\n- one\n- it"),
            "## Title\n\n- one…"
        );
        assert_eq!(super::cut_for_drawing("## Hea"), "## Hea…");
        assert_eq!(super::cut_for_drawing("one - tw"), "one…");
        assert_eq!(super::cut_for_drawing("café - él"), "café…");
        assert_eq!(super::cut_for_drawing("hello wor"), "hello…");
        assert_eq!(super::cut_for_drawing("longword"), "longword…");
        assert_eq!(super::cut_for_drawing("café él"), "café…");
        assert_eq!(super::cut_for_drawing("hello **"), "hello **…");
        assert_eq!(super::cut_for_drawing(""), "…");
        assert_eq!(
            super::cut_for_drawing("Read [the report](https://example.com/long"),
            "Read the report…"
        );
        assert_eq!(super::cut_for_drawing("Read [the rep"), "Read the rep…");
        assert_eq!(
            super::cut_for_drawing("Read https://example.com/long"),
            "Read https://example.com/long…"
        );
    }

    #[test]
    fn a_cut_link_shows_its_words_without_a_shortened_link() {
        for (excerpt, expected) in [
            ("Read [the report](https://example.com/part", "the report"),
            (
                "Read [wiki](https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "wiki",
            ),
            ("Read [wiki](<https://example.com/part)", "wiki"),
            ("Read [the rep", "the rep"),
            ("Read https://example.com/part", "https://example.com/part"),
            ("Read https://example.com/part.", "https://example.com/part"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
                .unwrap()["topics"][0]
                .clone();
            row["id"] = 500.into();
            row["root_text"] = excerpt.into();
            row["root_more"] = true.into();
            fake.serve(
                EVAL,
                crate::fixtures::topics::page(&json!({ "topics": [row] }).to_string(), "work=eval"),
            );
            let mut rt = opened(&fake, PHONE, "channel-eval");
            let words = texts(&rt);
            assert!(words.iter().any(|w| w.contains(expected)), "{words:?}");
            assert!(
                !words.iter().any(|w| w.contains('[') || w.contains("](")),
                "{words:?}"
            );
            assert_ne!(
                rt.accessibility_action_by_role(
                    "link",
                    expected,
                    rune::rune_a11y::Action::Click,
                    None
                ),
                Ok(true)
            );
            assert!(rt.take_url_requests().is_empty());
        }
    }

    #[test]
    fn an_earlier_address_stays_pressable_when_a_longer_address_is_cut() {
        for (excerpt, label, expected_url, partial_label) in [
            (
                "See https://github.com/org/repo and https://github.com/org/repo/issues/1.",
                "https://github.com/org/repo",
                "https://github.com/org/repo",
                "https://github.com/org/repo/issues/1",
            ),
            (
                "See www.example.com/repo and www.example.com/repo/issues/1.",
                "www.example.com/repo",
                "http://www.example.com/repo",
                "www.example.com/repo/issues/1",
            ),
            (
                "See [repo](https://example.com/repo) and https://example.com/repo",
                "repo",
                "https://example.com/repo",
                "https://example.com/repo",
            ),
        ] {
            let fake = Arc::new(Fake::console());
            let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
                .unwrap()["topics"][0]
                .clone();
            row["id"] = 500.into();
            row["root_text"] = excerpt.into();
            row["root_more"] = true.into();
            fake.serve(
                EVAL,
                crate::fixtures::topics::page(&json!({ "topics": [row] }).to_string(), "work=eval"),
            );
            let mut rt = opened(&fake, PHONE, "channel-eval");
            assert_ne!(
                rt.accessibility_action_by_role(
                    "link",
                    partial_label,
                    rune::rune_a11y::Action::Click,
                    None
                ),
                Ok(true)
            );
            assert_eq!(
                rt.accessibility_action_by_role(
                    "link",
                    label,
                    rune::rune_a11y::Action::Click,
                    None
                ),
                Ok(true)
            );
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.take_url_requests(), [expected_url]);
        }
    }

    #[test]
    fn an_unopened_channel_root_draws_markdown_not_its_markers() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["root_text"] = "A **bold** entry".into();
        row["root_more"] = false.into();
        fake.serve(
            EVAL,
            crate::fixtures::topics::page(&json!({ "topics": [row] }).to_string(), "work=eval"),
        );
        let rt = opened(&fake, PHONE, "channel-eval");
        let words = texts(&rt);
        assert!(
            !words.iter().any(|w| w.contains("**")),
            "Markdown markers drawn as typed: {words:?}"
        );
    }

    #[test]
    fn the_whole_root_is_drawn_as_markdown_with_its_links_beyond_the_cut() {
        let mut rt =
            cut_root_whole("The start and **the** rest, see [the docs](https://example.com/docs)");
        rt.click("more-500");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.whole.get(&500).is_some_and(Option::is_some))
            })
        });
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        assert!(
            words.iter().any(|w| w == "the docs"),
            "the link is drawn by its words: {words:?}"
        );
        assert!(
            !words.iter().any(|w| w.contains("](") || w.contains("**")),
            "no mark as typed: {words:?}"
        );
    }

    #[test]
    fn show_more_on_a_stand_ups_entry_draws_its_summary_not_its_root() {
        let fake = Arc::new(Fake::console());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["root_text"] = "The summary".into();
        row["root_more"] = true.into();
        row["standup"] = json!({"post": 501});
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let posts = json!([
            {"id": 500, "at": 1, "sender": "yardd", "kind": "post", "text": "The reports", "folded": true},
            {"id": 501, "at": 2, "sender": "flywheel", "kind": "reply", "text": "The summary of the day"},
            // One role to another after it, in words that start the same.
            {"id": 502, "at": 3, "sender": "design", "kind": "reply", "text": "The summary left me out"},
        ]);
        let thread = json!({"id": 500, "title": "Stand-up", "state": "open", "members": ["flywheel"],
            "standup": {"summary": {"id": 501, "unread": true}, "folded": 1}, "posts": posts});
        fake.serve("/api/topics/500", thread.to_string());
        let mut rt = opened(&fake, PHONE, "channel-eval");
        rt.click("more-500");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.whole.get(&500).is_some_and(Option::is_some))
            })
        });
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        assert!(
            words.contains(&"The summary of the day".to_owned()),
            "{words:?}"
        );
        assert!(!words.contains(&"The reports".to_owned()));
        assert!(!words.contains(&"The summary left me out".to_owned()));
    }

    /// A channel holding one stand-up's entry, opened by yardd at `OPENED`, with `standup` as
    /// the read gives it.
    fn stand_up(standup: Value) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for (role, hash) in [("yardd", "yard-hash"), ("chief", "chief-hash")] {
            nav["roles"][role] =
                json!({"mark": {"glyph": "key", "colour": "green"}, "picture": hash});
        }
        fake.serve("/api/nav", nav.to_string());
        let mut row: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        row["id"] = 500.into();
        row["from"] = "yardd".into();
        row["at"] = OPENED.into();
        row["replies"] = 0.into();
        row["root_text"] = "The summary".into();
        row["standup"] = standup;
        let body = json!({ "topics": [row] }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        opened(&fake, PHONE, "channel-eval")
    }

    const OPENED: i64 = 1_796_219_000_000;
    const WRITTEN: i64 = OPENED + 33 * 60_000;

    #[test]
    fn a_stand_ups_entry_shows_who_wrote_its_text_and_when() {
        let mut rt = stand_up(json!({"post": 501, "post_sender": "chief", "post_at": WRITTEN}));
        // Both roles' pictures have loaded.
        crate::ui::mark::land("yard-hash", 1, 1, vec![0; 4]);
        crate::ui::mark::land("chief-hash", 1, 1, vec![255; 4]);
        rt.update(|_, _| {});
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        assert!(words.contains(&crate::ui::home::name("chief")), "{words:?}");
        assert!(words.contains(&super::hm(WRITTEN)), "{words:?}");
        assert!(
            !words.contains(&crate::ui::home::name("yardd")),
            "{words:?}"
        );
        assert!(!words.contains(&super::hm(OPENED)), "{words:?}");
        // The picture is the writer's, and a press opens it.
        crate::ui_tests::tap(&mut rt, "face-chief");
        let mut opened = None;
        rt.update(|st, _| {
            if let Screen::Image(i) = st.top() {
                opened = i.face.as_ref().map(|f| (f.role.clone(), f.hash.clone()));
            }
        });
        assert_eq!(opened, Some(("chief".to_owned(), "chief-hash".to_owned())));
    }

    #[test]
    fn a_stand_ups_entry_from_an_older_server_shows_its_root() {
        let rt = stand_up(json!({"post": 501}));
        let words = texts(&rt);
        assert!(words.contains(&crate::ui::home::name("yardd")), "{words:?}");
        assert!(words.contains(&super::hm(OPENED)), "{words:?}");
    }

    #[test]
    fn show_more_keeps_the_entry_top_at_the_channel_foot() {
        let mut rt = cut_root_whole(&"The whole post has more words. ".repeat(120));
        let top = element(&rt, "entry-500").unwrap().rect[1];
        rt.click("more-500");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.whole.get(&500).is_some_and(Option::is_some))
            })
        });
        rt.frame(1.0 / 60.0);
        let after = element(&rt, "entry-500").unwrap().rect[1];
        assert!(
            (top - after).abs() <= 1.0,
            "entry top moved from {top} to {after}"
        );
    }

    /// The channel's page of `count` threads, ids 500 up, with `cut`'s root cut short.
    fn page_of(count: u64, cut: u64) -> String {
        let row: Value =
            serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()["topics"][0]
                .clone();
        let rows: Vec<Value> = (500..500 + count)
            .map(|id| {
                let mut row = row.clone();
                row["id"] = id.into();
                row["root_text"] = format!("Root {id}").into();
                row["root_more"] = (id == cut).into();
                row["replies"] = 0.into();
                row
            })
            .collect();
        crate::fixtures::topics::page(&json!({ "topics": rows }).to_string(), "work=eval")
    }

    fn top_of(rt: &Runtime<State>, id: u64) -> f32 {
        element(rt, &format!("entry-{id}")).unwrap().rect[1]
    }

    #[test]
    fn show_more_holds_a_long_channel_still_until_the_owner_returns_to_its_foot() {
        // The cut root's place from the last, and whether the owner scrolls up first.
        for (size, back, up) in [
            (PHONE, 0, false),
            (PHONE, 1, false),
            (MAC, 0, false),
            (MAC, 1, false),
            (PHONE, 1, true),
            (MAC, 0, true),
        ] {
            let case = format!("{size:?}, {back} from the last, scrolled up {up}");
            let fake = Arc::new(Fake::console());
            // Rows are drawn oldest first: the highest id is at the foot.
            let cut = 529 - back;
            fake.serve(EVAL, page_of(30, cut));
            let mut thread: Value =
                serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
            thread["id"] = cut.into();
            thread["posts"][0]["text"] = "The whole post has more words. ".repeat(120).into();
            let path = format!("/api/topics/{cut}");
            fake.serve(&path, thread.to_string());
            let mut rt = opened(&fake, size, "channel-eval");
            rt.frame(1.0 / 60.0);
            // Positive is up, towards the older posts.
            let scroll = |rt: &mut Runtime<State>, by: f32| {
                rt.wheel(size.0 - 100.0, 400.0, by);
                for _ in 0..60 {
                    rt.frame(1.0 / 60.0);
                }
            };
            if up {
                scroll(&mut rt, 40.0);
            }
            let top = top_of(&rt, cut);
            fake.hold_reads(&path);
            // The pointer's own events: `rt.click` settles the screen first, which lands a
            // list near its foot back on it.
            let [x, y, w, h] = element(&rt, &format!("more-{cut}")).unwrap().rect;
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(1.0 / 60.0);
            assert!(
                (top_of(&rt, cut) - top).abs() <= 1.0,
                "moved on the press: {case}"
            );
            // A scroll before the text lands wins.
            if up {
                scroll(&mut rt, 30.0);
            }
            let top = top_of(&rt, cut);
            fake.release_reads();
            until(&mut rt, |st| {
                st.screens.iter().any(|(_, s)| {
                    matches!(s, Screen::Channel(c) if c.whole.values().any(Option::is_some))
                })
            });
            assert!(
                (top_of(&rt, cut) - top).abs() <= 1.0,
                "moved on landing: {case}"
            );

            // A new post does not move the list.
            let top = top_of(&rt, cut);
            fake.serve(EVAL, page_of(31, cut));
            let arrive = |rt: &mut Runtime<State>, rows: usize| {
                for _ in 0..100 {
                    rt.frame(10.1);
                    if channel(rt, move |c| c.rows.len() == rows) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert!(channel(rt, move |c| c.rows.len() == rows));
                rt.frame(1.0 / 60.0);
            };
            arrive(&mut rt, 31);
            assert!(
                (top_of(&rt, cut) - top).abs() <= 1.0,
                "followed a new post: {case}"
            );

            // Back at the foot, the next one is followed.
            scroll(&mut rt, -1.0e6);
            fake.serve(EVAL, page_of(32, cut));
            arrive(&mut rt, 32);
            let [at, max] = channel(&mut rt, |c| c.reach.get().unwrap());
            assert!((max - at).abs() <= 1.0, "left {at} of {max}: {case}");
        }
    }

    #[test]
    fn show_less_that_leaves_a_channel_at_its_foot_follows_the_next_post() {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            fake.serve(EVAL, page_of(30, 527));
            let mut thread: Value =
                serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
            thread["id"] = 527.into();
            thread["posts"][0]["text"] = "One.\n\nTwo.\n\nThree.".into();
            fake.serve("/api/topics/527", thread.to_string());
            let mut rt = opened(&fake, size, "channel-eval");
            rt.frame(1.0 / 60.0);
            rt.click("more-527");
            until(&mut rt, |st| {
                st.screens.iter().any(|(_, s)| {
                    matches!(s, Screen::Channel(c) if c.whole.values().any(Option::is_some))
                })
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.scroll_at_bottom("channel-list"), Some(false), "{size:?}");
            // The pointer's own events, as below: `rt.click` would land the list on its foot.
            let [x, y, w, h] = element(&rt, "more-527").unwrap().visible;
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(1.0 / 60.0);
            fake.serve(EVAL, page_of(31, 527));
            for _ in 0..100 {
                rt.frame(10.1);
                if channel(&mut rt, |c| c.rows.len() == 31) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(channel(&mut rt, |c| c.rows.len() == 31));
            rt.frame(1.0 / 60.0);
            let at = rt.scroll_offset_f64("channel-list").unwrap().1;
            let max = rt.scroll_max_f64("channel-list").unwrap().1;
            assert!((max - at).abs() <= 1.0, "{size:?}: left {at} of {max}");
        }
    }

    #[test]
    fn closing_a_long_channel_entry_returns_show_more_to_view() {
        let fake = Arc::new(Fake::console());
        fake.serve(EVAL, page_of(30, 527));
        let mut thread: Value =
            serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
        thread["id"] = 527.into();
        thread["posts"][0]["text"] = "A paragraph.\n\n".repeat(250).into();
        fake.serve("/api/topics/527", thread.to_string());
        let mut rt = opened(&fake, PHONE, "channel-eval");
        for _ in 0..30 {
            if element(&rt, "more-527").is_some_and(|e| e.visible[3] > 0.0) {
                break;
            }
            rt.wheel(PHONE.0 - 100.0, 400.0, 100.0);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
        }
        rt.click("more-527");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if c.whole.get(&527).is_some_and(Option::is_some)))
        });
        rt.update(|_, tx| tx.scroll_into_view("more-527"));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let [x, y, w, h] = element(&rt, "more-527").unwrap().visible;
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let button = element(&rt, "more-527").unwrap();
        let list = element(&rt, "channel-list").unwrap();
        assert!(
            button.rect[1] >= list.rect[1] - 1.0
                && button.rect[1] + button.rect[3] <= list.rect[1] + list.rect[3] + 1.0,
            "Show more must be fully visible: {:?}",
            button.rect
        );
    }

    #[test]
    fn show_more_on_a_cut_root_draws_it_whole_and_show_less_cuts_it_again() {
        let mut rt = cut_root();
        let words = texts(&rt);
        assert!(words.contains(&"The…".to_owned()));
        assert!(words.contains(&"Show more".to_owned()));

        rt.click("more-500");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.whole.get(&500).is_some_and(Option::is_some))
            })
        });
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        assert!(words.contains(&"The start and the rest".to_owned()));
        assert!(words.contains(&"Show less".to_owned()));
        assert!(
            matches!(rt.state.top(), Screen::Channel(_)),
            "the press does not open the thread"
        );
        let more = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("more-500"))
            .expect("the button");
        assert_eq!(more.expanded, Some(true));

        rt.click("more-500");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let words = texts(&rt);
        assert!(words.contains(&"The…".to_owned()));
        assert!(words.contains(&"Show more".to_owned()));
        assert!(channel(&mut rt, |c| c.whole.is_empty()));
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(
            focused.is_some_and(|p| p.contains("more-500")),
            "Show more has focus"
        );
    }
}
