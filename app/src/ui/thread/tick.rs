//! The tick on the owner's post: a bare check at the end of its text, grey once `yardd` has
//! stored it and blue once every role that owes has picked it up, its state in words on its
//! label, on hover and on a long press (console-api.md, The thread, The tick; t-845).
//!
//! The check stands after the last word, or on a line of its own after a block.

use std::collections::HashSet;

use rune::{El, InlineBox, icon, row, text};
use rune_kit::markdown::{Block, Dialect, parse_with};
use rune_kit::{InlineBoxItem, InlineDecorations, Kit, Markdown, TextRole};

use super::{Read, Thread, hm, toggle};
use crate::client::thread::{PickedUp, Post};
use crate::ui::code::Doc;
use crate::ui::{State, cards, home, tables};

/// What stands in the source for the tick until the Markdown's text hook draws it there: the
/// first private-use character the post does not carry, so the post's own text is never taken
/// for it.
fn stand_in(src: &str) -> Option<char> {
    ('\u{E000}'..='\u{F8FF}').find(|c| !src.contains(*c))
}

/// The tick's height against the text's size: Inter's x-height.
const X_HEIGHT: f32 = 0.55;

/// Holds the tick to the word before it: the line does not break between them.
const NBSP: char = '\u{00A0}';

/// The space before the tick against the text's size: a no-break space in Inter.
const GAP: f32 = 0.28;

/// What the tick says: "Sent" while it is grey, and once every role has it (blue), who picked
/// the post up and when, one line per role: the state that chooses the colour chooses the words.
fn words(picked_up: &[PickedUp], by_all: bool) -> String {
    if !by_all || picked_up.is_empty() {
        return "Sent".to_owned();
    }
    picked_up
        .iter()
        .map(|u| format!("Picked up by {}, {}", home::name(&u.role), hm(u.at)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The screen a tick is drawn on, which holds whether its words are open.
#[derive(Debug, Clone, Copy)]
pub(crate) enum On {
    Thread(u64),
    Channel,
}

/// One post's tick: in an open thread, on a channel's entry, or on a Direct message.
pub(crate) struct Tick {
    on: On,
    post: u64,
    by_all: bool,
    said: String,
}

impl Tick {
    pub(crate) fn new(on: On, post: u64, picked_up: &[PickedUp], by_all: bool) -> Tick {
        let said = words(picked_up, by_all);
        Tick {
            on,
            post,
            by_all,
            said,
        }
    }

    /// The tick of `p`, when it carries one.
    pub(crate) fn of(on: On, p: &Post) -> Option<Tick> {
        carries(p).then(|| Tick::new(on, p.id, &p.picked_up, p.picked_up_by_all))
    }

    /// The tick as a bare mark, to stand in a row of its own making (a folded question's answer).
    pub(crate) fn glyph(&self, k: &Kit) -> El {
        let glyph = icon(k.glyph.check, k.ty.body.size * X_HEIGHT).color(ink(self.by_all, k));
        mark(self.on, self.post, &self.said, glyph)
    }

    /// The tick on a line of its own, at its start, after a post that ends in a block that is not
    /// text, or in an image file.
    pub(crate) fn own_line(&self, k: &Kit) -> El {
        row().w_full().child(self.glyph(k))
    }

    /// The tick's words under the post, while a long press holds them open.
    pub(crate) fn said(&self, open: &HashSet<u64>, k: &Kit) -> Option<El> {
        open.contains(&self.post).then(|| {
            text(self.said.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key(format!("tick-said-{}", self.post))
        })
    }
}

/// The Markdown `md` makes of `shown`, with `tick` after its last word unless an image follows
/// the text (`image`); and whether it went there. When it did not, it goes on [`Tick::own_line`].
pub(in crate::ui) fn drawn(
    shown: String,
    tick: Option<&Tick>,
    image: bool,
    doc: Doc,
    k: &Kit,
    md: impl FnOnce(&str) -> Markdown,
) -> (El, bool) {
    let ticked = tick
        .filter(|_| !image)
        .and_then(|t| after_last_word(&shown).map(|placed| (t, placed)));
    let (built, inline) = match ticked {
        Some((tick, (shown, mark))) => {
            let keep = !tables::fitted(&shown);
            let md = hook(md(&shown), tick, k, mark, keep);
            (tables::build_hooked(md, &shown, doc, k), true)
        }
        None => (tables::build(md(&shown), &shown, doc, k), false),
    };
    (built, inline)
}

/// Whether the post carries a tick: the owner's own posts do.
pub(crate) fn carries(p: &Post) -> bool {
    p.sender == "owner" && p.kind != "event"
}

/// `src` with the tick's stand-in after its last word, held to that word by a no-break space,
/// and the stand-in; or `None` when the text ends in a block that is not text (a code block, an
/// image, a table or a rule): then the tick goes on its own line after it ([`own_line`]).
pub(crate) fn after_last_word(src: &str) -> Option<(String, char)> {
    let src = src.trim_end();
    let mark = stand_in(src)?;
    // A Setext heading's underline is not text: the stand-in goes at the end of the line above.
    let at = setext_line_end(src).unwrap_or(src.len());
    let shown = format!("{}{NBSP}{mark}{}", &src[..at], &src[at..]);
    let parse = |s: &str| parse_with(s, Dialect::new().html_as_text(true));
    let (before, after) = (parse(src), parse(&shown));
    // The stand-in must not change what the text is, as it would turn a `---` heading's line
    // into text.
    let same = before.len() == after.len()
        && std::iter::zip(&before, &after)
            .all(|(a, b)| std::mem::discriminant(a) == std::mem::discriminant(b));
    (same && ends_in_mark(&after, mark)).then_some((shown, mark))
}

/// Where the line above a Setext heading's underline (`===` or `---` under a text line) ends.
fn setext_line_end(src: &str) -> Option<usize> {
    let (above, last) = src.rsplit_once('\n')?;
    let under = last.trim();
    let underline =
        !under.is_empty() && (under.chars().all(|c| c == '=') || under.chars().all(|c| c == '-'));
    let text = above.rsplit('\n').next().unwrap_or_default();
    (underline && !text.trim().is_empty() && last.len() - last.trim_start().len() < 4)
        .then_some(above.len())
}

/// Whether the last text the blocks draw is a paragraph or heading ending in the stand-in.
fn ends_in_mark(blocks: &[Block], mark: char) -> bool {
    match blocks.last() {
        Some(Block::Para(i) | Block::Heading(_, i)) => i.text.trim_end().ends_with(mark),
        Some(Block::List { items, .. }) => {
            items.last().is_some_and(|item| ends_in_mark(item, mark))
        }
        Some(Block::Quote(inner)) => ends_in_mark(inner, mark),
        _ => false,
    }
}

/// The Markdown with its stand-in drawn as the tick, sized to the text it ends. The tick takes
/// the no-break space before it too, so neither is read out or copied, and brings the space's
/// width along as its own padding.
/// With `keep` false the hook has no key, so the library builds the table rows every frame
/// (ui/tables.rs).
fn hook(md: Markdown, t: &Tick, k: &Kit, mark: char, keep: bool) -> Markdown {
    let (on, post, glyph, ink, said) = (
        t.on,
        t.post,
        k.glyph.check,
        ink(t.by_all, k),
        t.said.clone(),
    );
    let key = (
        post,
        mark,
        t.by_all,
        said.clone(),
        [ink.r, ink.g, ink.b, ink.a].map(f32::to_bits),
    );
    let md = md.on_inline_text(move |ctx, content| {
        let Some(at) = content.rfind(mark) else {
            return InlineDecorations::new();
        };
        let start = at - NBSP.len_utf8();
        let size = ctx.font().size * X_HEIGHT;
        let gap = ctx.font().size * GAP;
        let tick = row()
            .pl(gap)
            .child(self::mark(on, post, &said, icon(glyph, size).color(ink)));
        InlineDecorations::new().with_inline_box(
            InlineBoxItem::replace(
                start..at + mark.len_utf8(),
                // The replacement is an inline box, so the no-break space alone cannot hold it
                // to the word when the line wraps.
                InlineBox::new(size + gap, size).keep_with_prev(true),
                tick,
            )
            .copy_replaced(false)
            .a11y_exclude_replaced(true),
        )
    });
    if keep { md.on_inline_text_key(key) } else { md }
}

/// The words of the ticks a post draws under it: its own, and the one on an owner's answer
/// folded into its question card, which has no post to draw them under.
pub(crate) fn saids(t: &Thread, p: &Post, k: &Kit) -> Vec<El> {
    let folded = match (&t.read, &p.question) {
        (Read::Ready(thread), Some(q)) => cards::answer_of(p, q, &thread.posts)
            .filter(|a| a.opt.is_some() && a.post.sender == "owner")
            .and_then(|a| Tick::of(On::Thread(t.id), a.post)?.said(&t.ticks, k)),
        _ => None,
    };
    let own = Tick::of(On::Thread(t.id), p).and_then(|tick| tick.said(&t.ticks, k));
    own.into_iter().chain(folded).collect()
}

/// Whether a key is a tick the drawings keep: the posts the thread-tick screens and tests draw.
#[cfg(test)]
pub(crate) fn is_tick(key: &str) -> bool {
    [
        "tick-10", "tick-13", "tick-30", "tick-70", "tick-75", "tick-80", "tick-85", "tick-90",
        "tick-91", "tick-92", "tick-100", "tick-101", "tick-102", "tick-103", "tick-801",
        "tick-802", "tick-803", "tick-804", "tick-805", "tick-810",
    ]
    .contains(&key)
}

/// Grey while stored, blue once picked up by all: the same mark, so nothing moves.
fn ink(by_all: bool, k: &Kit) -> rune::Color {
    if by_all {
        k.role_color(TextRole::Link)
    } else {
        k.c.text_muted
    }
}

fn mark(on: On, post: u64, said: &str, glyph: El) -> El {
    glyph
        .key(format!("tick-{post}"))
        .role("image")
        .label(said)
        .help(said)
        .on_long_press(move |st: &mut State, _, _| match on {
            On::Thread(thread) => toggle(|t| &mut t.ticks, thread, post)(st),
            On::Channel => crate::ui::channel::toggle_tick(st, post),
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::thread::refresh;
    use crate::ui::thread::tests::opened;
    use crate::ui_tests::{PHONE, WIDE, compare, drawing, has, rect};

    /// Thirty past eight, as the posts below are timed.
    const AT: i64 = 1_796_209_800_000;

    fn owner_post(id: u64, minute: i64, text: &str, picked: bool) -> serde_json::Value {
        let picked_up: Vec<_> = if picked {
            vec![serde_json::json!({"role": "design", "at": AT + minute * 60_000 + 20_000})]
        } else {
            vec![]
        };
        serde_json::json!({"id": id, "at": AT + minute * 60_000, "sender": "owner", "kind": "reply",
            "text": text, "picked_up": picked_up, "picked_up_by_all": picked, "files": []})
    }

    /// A Direct thread with design: a run of three of the owner's posts, the first not yet
    /// picked up unless `first`; a post that wraps to three lines at `size`; and one that ends
    /// in a code block.
    fn ticks(first: bool, size: (f32, f32)) -> String {
        let long = if size == PHONE {
            "The rollout waits for the queue to drain, then the front door switches over and the old path stays up for a day."
        } else {
            "The rollout waits for the queue to drain, then the front door switches over and the old path stays up for a day while design reads the logs twice and then reads them a third time before anyone signs off on the move."
        };
        let posts = vec![
            owner_post(801, 0, "Is the rollout ready?", first),
            owner_post(802, 1, "And the front door?", true),
            owner_post(803, 2, "Ship it when both are green.", true),
            serde_json::json!({"id": 806, "at": AT + 3 * 60_000, "sender": "design", "kind": "reply",
                "text": "Both green.", "picked_up": [], "picked_up_by_all": false, "files": []}),
            owner_post(804, 10, long, true),
            owner_post(805, 11, "Run this first:\n\n```\ncargo test\n```", true),
        ];
        serde_json::json!({"id": 800, "title": "The rollout", "state": "open", "kind": "note",
            "to": "design", "members": ["owner", "design"], "posts": posts})
        .to_string()
    }

    fn open(first: bool, size: (f32, f32)) -> (Arc<Fake>, Runtime<State>) {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/800", ticks(first, size));
        let rt = opened(&fake, size, 800);
        (fake, rt)
    }

    fn label_of(rt: &Runtime<State>, key: &str) -> Option<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .and_then(|e| e.label)
    }

    /// The tick's line in the drawing: its place, size and colours.
    fn drawn(rt: &mut Runtime<State>, key: &str) -> String {
        let at = format!("{key} ");
        drawing(rt)
            .lines()
            .find(|l| l.starts_with(&at))
            .unwrap_or_default()
            .to_owned()
    }

    /// The colour the drawing gives the tick's ink.
    fn ink_of(line: &str) -> &str {
        let ink = line.split_whitespace().find_map(|w| w.strip_prefix("ink="));
        ink.unwrap_or_else(|| panic!("no ink in {line:?}"))
    }

    #[test]
    fn each_tick_ends_its_text_and_a_code_block_puts_it_on_a_line_of_its_own() {
        for (size, name) in [(PHONE, "thread-ticks-390"), (WIDE, "thread-ticks-1200")] {
            let (_fake, mut rt) = open(false, size);
            let line = 22.4;
            for id in [801, 802, 803, 804] {
                let [tx, ty, tw, th] = rect(&rt, &format!("tick-{id}"));
                let [bx, by, bw, bh] = rect(&rt, &format!("body-{id}"));
                // Inside the text, on its last line, and short of the column's edge.
                assert!(
                    tx > bx && tx + tw < bx + bw - 4.0,
                    "{name}: tick-{id} at {tx} in {bx}+{bw}"
                );
                assert!(
                    ty >= by + bh - line && ty + th <= by + bh,
                    "{name}: tick-{id} off the last line"
                );
                assert!(
                    th <= 16.0 * X_HEIGHT + 0.5,
                    "{name}: tick-{id} taller than an x"
                );
            }
            // The long post wraps to three lines, its tick after the last word.
            let lines = (rect(&rt, "body-804")[3] / line).round();
            assert_eq!(lines, 3.0, "{name}: the long post's lines");
            // After the code block, at the start of a line of its own.
            let [tx, ty, ..] = rect(&rt, "tick-805");
            let [bx, by, _, bh] = rect(&rt, "body-805");
            assert!(
                (tx - bx).abs() < 0.5 && ty >= by + bh,
                "{name}: tick-805 at {tx},{ty}"
            );
            assert!(!has(&rt, "tick-806"), "a role's post carries none");
            assert_eq!(label_of(&rt, "tick-801").as_deref(), Some("Sent"));
            let tree = rt.accessibility_json().to_string();
            assert!(
                !tree.contains('\u{E000}') && !tree.contains("\\ue000") && !tree.contains('\u{A0}'),
                "{name}: the stand-in is read out"
            );
            assert!(
                label_of(&rt, "tick-802").is_some_and(|l| l.starts_with("Picked up by Design, "))
            );
            let (grey, blue) = (drawn(&mut rt, "tick-801"), drawn(&mut rt, "tick-802"));
            assert_ne!(ink_of(&grey), ink_of(&blue), "grey, then blue");
            assert_eq!(ink_of(&blue), ink_of(&drawn(&mut rt, "tick-803")));
            compare(&mut rt, name);
        }
    }

    #[test]
    fn narrow_thread_tick_stays_with_last_word() {
        let fake = Arc::new(Fake::console());
        let post = owner_post(
            801,
            0,
            "A third text that is rather long so that it has to wrap onto more than one line in the channel list to see how it does",
            false,
        );
        fake.serve("/api/topics/800", serde_json::json!({"id": 800, "title": "The rollout", "state": "open", "kind": "note", "to": "design", "members": ["owner", "design"], "posts": [post]}).to_string());
        let rt = opened(&fake, (320.0, 568.0), 800);
        let [bx, _, _, _] = rect(&rt, "body-801");
        let [tx, _, _, _] = rect(&rt, "tick-801");
        assert!(
            tx > bx + 10.0,
            "tick alone at start of line: body x={bx}, tick x={tx}"
        );
    }

    #[test]
    fn a_pick_up_turns_the_tick_blue_and_names_who_without_moving_the_post() {
        let (fake, mut rt) = open(false, PHONE);
        let (tick, post) = (rect(&rt, "tick-801"), rect(&rt, "post-801"));
        let before = drawn(&mut rt, "tick-801");
        assert_eq!(label_of(&rt, "tick-801").as_deref(), Some("Sent"));
        fake.serve("/api/topics/800", ticks(true, PHONE));
        rt.update(|st, _| refresh(st, 800));
        for _ in 0..120 {
            if label_of(&rt, "tick-801").as_deref() != Some("Sent") {
                break;
            }
            rt.frame(1.0 / 60.0);
        }
        let label = label_of(&rt, "tick-801").unwrap_or_default();
        assert!(label.starts_with("Picked up by Design, "), "{label}");
        assert_eq!(
            (rect(&rt, "tick-801"), rect(&rt, "post-801")),
            (tick, post),
            "nothing moves"
        );
        let after = drawn(&mut rt, "tick-801");
        assert_ne!(ink_of(&before), ink_of(&after), "{before} / {after}");
        assert_eq!(
            ink_of(&after),
            ink_of(&drawn(&mut rt, "tick-802")),
            "the blue of the others"
        );
    }

    /// A thread with two roles whose one post (810) one of them has picked up, and the other too
    /// when `both`: the tick stays grey until the last one has it.
    fn two_roles(both: bool) -> String {
        let at = AT + 20_000;
        let mut picked_up = vec![serde_json::json!({"role": "design", "at": at})];
        if both {
            picked_up.push(serde_json::json!({"role": "flywheel", "at": at + 60_000}));
        }
        let post = serde_json::json!({"id": 810, "at": AT, "sender": "owner", "kind": "reply",
            "text": "Is it ready?", "picked_up": picked_up, "picked_up_by_all": both, "files": []});
        serde_json::json!({"id": 800, "title": "The rollout", "state": "open", "kind": "note",
            "to": "design", "members": ["owner", "design", "flywheel"], "posts": [post]})
        .to_string()
    }

    #[test]
    fn a_post_one_of_two_roles_has_picked_up_says_sent_until_the_last_one_has_it() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/800", two_roles(false));
        let mut rt = opened(&fake, PHONE, 800);
        let (tick, post) = (rect(&rt, "tick-810"), rect(&rt, "post-810"));
        let grey = drawn(&mut rt, "tick-810");
        assert_eq!(
            label_of(&rt, "tick-810").as_deref(),
            Some("Sent"),
            "one of two is still sent"
        );

        fake.serve("/api/topics/800", two_roles(true));
        rt.update(|st, _| refresh(st, 800));
        for _ in 0..120 {
            if label_of(&rt, "tick-810").as_deref() != Some("Sent") {
                break;
            }
            rt.frame(1.0 / 60.0);
        }
        let label = label_of(&rt, "tick-810").unwrap_or_default();
        let lines: Vec<_> = label.lines().collect();
        assert_eq!(lines.len(), 2, "{label}");
        assert!(
            lines[0].starts_with("Picked up by Design, ")
                && lines[1].starts_with("Picked up by Flywheel, ")
        );
        assert_ne!(
            ink_of(&grey),
            ink_of(&drawn(&mut rt, "tick-810")),
            "grey, then blue"
        );
        assert_eq!(
            (rect(&rt, "tick-810"), rect(&rt, "post-810")),
            (tick, post),
            "nothing moves"
        );
    }

    #[test]
    fn hover_on_the_mac_and_a_long_press_on_iphone_show_the_ticks_words() {
        let (_fake, mut rt) = open(false, WIDE);
        let [x, y, w, h] = rect(&rt, "tick-802");
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        rt.frame(rt.help_delay);
        rt.frame(0.5);
        let shown = rt.help_tooltip().map(|(text, _)| text.to_owned());
        assert!(shown.is_some_and(|t| t.starts_with("Picked up by Design, ")));

        let (_fake, mut rt) = open(false, PHONE);
        assert!(!has(&rt, "tick-said-801"));
        let [x, y, w, h] = rect(&rt, "tick-801");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.touch(1, rune::TouchPhase::Started, x, y, 10.0);
        for i in 1..=45 {
            rt.touch(1, rune::TouchPhase::Moved, x, y, 10.0 + f64::from(i) / 60.0);
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, rune::TouchPhase::Ended, x, y, 10.8);
        rt.frame(1.0 / 60.0);
        let said = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("tick-said-801"));
        assert_eq!(said.and_then(|e| e.text).as_deref(), Some("Sent"));
        assert!(
            !has(&rt, "post-copy-link"),
            "the post's own menu stays shut"
        );
    }

    /// The words of the tick on an owner's answer folded into its question card (iPhone's
    /// long press), which has no post of its own to draw them under.
    #[test]
    fn a_long_press_on_the_tick_of_a_folded_answer_shows_and_hides_its_words() {
        let question = serde_json::json!({"id": 831, "at": AT, "sender": "design", "kind": "question",
            "text": "Ship it now?", "to": "owner", "answered": 832, "picked_up": [],
            "picked_up_by_all": false, "files": [], "question": {"context": [], "recommendation": "",
            "options": [{"key": "A", "label": "Now", "recommended": false, "for": [], "against": []}]}});
        let mut answer = owner_post(832, 1, "A. Now", false);
        answer["kind"] = "answer".into();
        let thread = serde_json::json!({"id": 800, "title": "The rollout", "state": "open",
            "kind": "note", "to": "design", "members": ["owner", "design"],
            "posts": [question, answer]});
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/800", thread.to_string());
        let mut rt = opened(&fake, PHONE, 800);
        let press = |rt: &mut Runtime<State>| {
            let [x, y, w, h] = rect(rt, "tick-832");
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            rt.touch(1, rune::TouchPhase::Started, x, y, 10.0);
            for i in 1..=45 {
                rt.touch(1, rune::TouchPhase::Moved, x, y, 10.0 + f64::from(i) / 60.0);
                rt.frame(1.0 / 60.0);
            }
            rt.touch(1, rune::TouchPhase::Ended, x, y, 10.8);
            rt.frame(1.0 / 60.0);
        };
        assert!(!has(&rt, "tick-said-832"));
        press(&mut rt);
        let said = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("tick-said-832"));
        assert_eq!(said.and_then(|e| e.text).as_deref(), Some("Sent"));
        press(&mut rt);
        assert!(!has(&rt, "tick-said-832"));
    }

    /// A thread of the owner's posts that end in other things than plain text.
    fn endings() -> String {
        let image = serde_json::json!({"id": 7, "name": "wide.png", "kind": "png", "size": 3000,
            "width": 1600, "height": 800, "removed": false, "missing": false});
        let page = serde_json::json!({"id": 8, "name": "timeline.html", "kind": "html", "size": 300,
            "width": null, "height": null, "removed": false, "missing": false});
        let mut posts = vec![
            owner_post(821, 0, "Here it is", true),
            owner_post(822, 1, "Yes, drop the touch.", true),
            owner_post(823, 2, "Title\n---", true),
            owner_post(824, 3, "A \u{E000} first.\n\nThen the last.", true),
        ];
        posts[0]["files"] = serde_json::json!([image]);
        posts[1]["files"] = serde_json::json!([page]);
        serde_json::json!({"id": 800, "title": "The rollout", "state": "open", "kind": "note",
            "to": "design", "members": ["owner", "design"], "posts": posts})
        .to_string()
    }

    #[test]
    fn a_tick_follows_the_words_unless_an_image_or_a_stand_in_character_ends_the_post() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/800", endings());
        let rt = opened(&fake, PHONE, 800);
        // After an image: at the start of the line below it.
        let [tx, ty, ..] = rect(&rt, "tick-821");
        let [bx, ..] = rect(&rt, "body-821");
        let [_, iy, _, ih] = rect(&rt, "file-7");
        assert!(
            (tx - bx).abs() < 0.5 && ty >= iy + ih,
            "tick-821 at {tx},{ty}, the image ends at {}",
            iy + ih
        );
        // A document is a row below the text: the tick still ends the words.
        let [tx, ty, tw, th] = rect(&rt, "tick-822");
        let [bx, by, bw, bh] = rect(&rt, "body-822");
        assert!(
            tx > bx && tx + tw < bx + bw && ty >= by && ty + th <= by + bh,
            "tick-822 at {tx},{ty}"
        );
        // A Setext heading: after its words, not under it.
        let [tx, ty, tw, th] = rect(&rt, "tick-823");
        let [bx, by, bw, bh] = rect(&rt, "body-823");
        assert!(
            tx > bx && tx + tw < bx + bw && ty >= by && ty + th <= by + bh,
            "tick-823 at {tx},{ty}"
        );
        // The post's own stand-in character does not make a second tick, nor move the first.
        let count = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("tick-824"))
            .count();
        assert_eq!(count, 1, "one tick");
        let [tx, ty, tw, th] = rect(&rt, "tick-824");
        let [bx, by, bw, bh] = rect(&rt, "body-824");
        assert!(
            tx > bx && tx + tw < bx + bw && ty >= by + bh - 22.4 && ty + th <= by + bh,
            "tick-824 at {tx},{ty}"
        );
    }

    #[test]
    fn copying_a_post_copies_its_words_and_neither_the_tick_nor_the_space_before_it() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/800", endings());
        let mut rt = opened(&fake, PHONE, 800);
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        for (id, words) in [
            (822, "Yes, drop the touch."),
            (824, "A \u{E000} first.\n\nThen the last."),
        ] {
            rt.update(|_, tx| tx.select_all_text(format!("body-{id}")));
            rt.frame(1.0 / 60.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Command('c'),
                mods: rune::Mods {
                    cmd: true,
                    ..rune::Mods::default()
                },
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(
                clip.text().as_deref().map(String::as_str),
                Some(words),
                "post {id}"
            );
        }
    }

    #[test]
    fn the_tick_follows_the_last_word_of_text_and_not_a_block() {
        let at_end = |src: &str| after_last_word(src).map(|(s, mark)| s.ends_with(mark));
        assert_eq!(at_end("Ship it.\n"), Some(true));
        assert_eq!(at_end("# Done"), Some(true));
        assert_eq!(at_end("- one\n- two"), Some(true));
        assert_eq!(at_end("> quoted"), Some(true));
        assert_eq!(at_end("Run this:\n\n```\ncargo test\n```"), None);
        assert_eq!(at_end("Run this:\n\n```\ncargo test"), None);
        assert_eq!(at_end("![a](b.png)"), None);
        assert_eq!(at_end("| a |\n|---|\n| b |"), None);
        assert_eq!(at_end("Done.\n\n---"), None);
        assert_eq!(
            after_last_word("Title\n---"),
            Some(("Title\u{A0}\u{E000}\n---".to_owned(), '\u{E000}'))
        );
        assert_eq!(
            after_last_word("a\nb\n===").map(|(s, _)| s),
            Some("a\nb\u{A0}\u{E000}\n===".to_owned())
        );
        // A post that carries the first stand-in gets the next one, and keeps its own character.
        assert_eq!(
            after_last_word("A \u{E000} here"),
            Some(("A \u{E000} here\u{A0}\u{E001}".to_owned(), '\u{E001}'))
        );
    }
}
