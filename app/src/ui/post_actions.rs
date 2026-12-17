//! A post's actions (console-api.md, Screens, "A post's actions", "Reactions" and "Quoting a
//! part of a post"), on a post in a thread and on a channel entry's root: the hover bar on the
//! Mac, Rune's `SwipeRow` for the swipe to reply and for the one menu a long press, a right
//! click and the menu key open, the reaction chips, Quote, Share and Forward.

use std::cell::RefCell;

use rune::{El, Share, TextEdit, Tx, col, el, row};
use rune_kit::{
    Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, SwipeAction, SwipeRow, SwipeState,
    TextField,
};

use super::channel::Place;
use super::thread::Read;
use super::{Screen, State, attach, home};
use crate::client::picture::WriteError;
use crate::client::reactions::{self, Reaction};
use crate::client::topics;

/// A post an action is on: a post in thread `thread`, or a channel entry's root, whose post is
/// the thread's own id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct At {
    pub thread: u64,
    pub post: u64,
    pub entry: bool,
}

impl At {
    /// The key of what it is drawn in.
    fn key(&self) -> String {
        match self.entry {
            true => format!("acts-entry-{}", self.post),
            false => format!("acts-{}", self.post),
        }
    }
}

/// What the actions keep on the state.
pub struct Acts {
    /// The swipe of each row and the one whose menu is open.
    pub swipe: SwipeState<At>,
    /// The post under the pointer.
    hover: Option<At>,
    /// The post focus is in.
    focus: Option<At>,
    /// The text the owner has selected inside one post.
    pub(super) selected: Option<(At, String)>,
    /// The post the emoji picker is open for, and its search.
    picking: Option<At>,
    search: TextEdit,
    /// The post the Forward picker is open for.
    forwarding: Option<At>,
    /// Where the hover bar's More was last laid out: its menu opens under it.
    more_at: [f32; 2],
    /// A thread's ⋯ menu and its dialogs.
    pub(super) thread: super::thread::menu::ThreadMenu,
    /// What was shared and copied, for tests: Rune keeps its own records to itself.
    #[cfg(test)]
    pub shared: Vec<String>,
    #[cfg(test)]
    pub copied: Vec<String>,
}

impl Acts {
    pub fn new() -> Acts {
        Acts {
            swipe: SwipeState::new(),
            hover: None,
            focus: None,
            selected: None,
            picking: None,
            search: TextEdit::default(),
            forwarding: None,
            more_at: [0.0, 0.0],
            thread: Default::default(),
            #[cfg(test)]
            shared: Vec::new(),
            #[cfg(test)]
            copied: Vec::new(),
        }
    }
}

/// What a screen's view, which gets no state, needs of the actions: set at each frame.
struct Shown {
    swipe: SwipeState<At>,
    hover: Option<At>,
    focus: Option<At>,
    selected: Option<At>,
    phone: bool,
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::new(Shown {
        swipe: SwipeState::new(),
        hover: None,
        focus: None,
        selected: None,
        phone: false,
    });
}

/// Keeps what the views draw of the actions for this frame.
pub(super) fn show(st: &State) {
    SHOWN.with(|s| {
        *s.borrow_mut() = Shown {
            swipe: st.acts.swipe.clone(),
            hover: st.acts.hover,
            focus: st.acts.focus,
            selected: st.acts.selected.as_ref().map(|(at, _)| *at),
            phone: st.device.phone,
        }
    });
}

/// Whether the owner has text selected in `at`.
pub(super) fn selecting(at: At) -> bool {
    SHOWN.with(|s| s.borrow().selected == Some(at))
}

/// Whether the app runs on the iPhone, as last drawn.
pub(super) fn phone() -> bool {
    SHOWN.with(|s| s.borrow().phone)
}

/// Watches the selection in post `at`'s text: Quote is offered while some of it is selected.
pub(super) fn selected(at: At) -> impl Fn(&mut State, &rune::SelectionChange, &mut Tx) + 'static {
    move |st, change, _| match change.selection().map(|s| s.text()) {
        Some(words) if !words.trim().is_empty() => {
            st.acts.selected = Some((at, words.to_owned()));
        }
        _ => {
            if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
                st.acts.selected = None;
            }
        }
    }
}

/// `said` with Quote beside the selection in it while some of its text is selected: under it on
/// the iPhone, over it on the Mac. `said` is always held the same way, and Quote is keyed, so
/// offering Quote moves nothing and the selection it answers stays where it is.
pub(super) fn quote_button(said: El, at: At, k: &Kit) -> El {
    let out = rune::col().w_full().min_w(0.0).gap(4.0);
    if !selecting(at) {
        return out.child(said);
    }
    let button = row().key(format!("quote-row-{}", at.post)).child(
        Button::new("Quote")
            .variant(ButtonVariant::Outline)
            .help("Quote the selection in the reply")
            .on_press(|st: &mut State, tx: &mut Tx| quote_selected(st, tx))
            .build(k)
            .key(format!("quote-{}", at.post)),
    );
    match phone() {
        true => out.child(said).child(button),
        false => out.child(button).child(said),
    }
}

/// The reactions any button offers in one press.
const QUICK: [(&str, &str); 3] = [("+1", "+1"), ("👍", "thumbs up"), ("👀", "eyes")];

/// `child`, a post or an entry, in Rune's swipe row: a swipe right replies, and a long press, a
/// right click and the menu key open its menu. On the Mac the hover bar shows over its top
/// right while the pointer or focus is on it.
pub(super) fn wrap(at: At, label: String, child: El, k: &Kit) -> El {
    SHOWN.with(|s| {
        let s = s.borrow();
        let swipe = SwipeRow::new(at.key(), at, &s.swipe, child)
            .leading(
                SwipeAction::new("reply", "Reply")
                    .on_trigger_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
            )
            .leading_full_swipe(true)
            .label(label)
            .context_menu(true)
            .bind(|st: &mut State| &mut st.acts.swipe)
            .build(k);
        let hovered = !s.phone && (s.hover == Some(at) || s.focus == Some(at));
        let mut out = el()
            .key(format!("{}-row", at.key()))
            .w_full()
            .on_hover_change(move |st: &mut State, on: bool, _: &mut Tx| {
                if on {
                    st.acts.hover = Some(at);
                } else if st.acts.hover == Some(at) {
                    st.acts.hover = None;
                }
            })
            .on_focus_within_change(move |st: &mut State, within: bool, _: &mut Tx| {
                if within {
                    st.acts.focus = Some(at);
                } else if st.acts.focus == Some(at) {
                    st.acts.focus = None;
                }
            })
            .child(swipe);
        if hovered {
            out = out
                .fill(k.c.layer_01)
                .child(bar(at, k).pin(None, Some(-14.0), Some(8.0), None));
        }
        out
    })
}

/// The hover bar: the three quick reactions, Add reaction, Reply in thread, Forward and More.
fn bar(at: At, k: &Kit) -> El {
    let id = at.key();
    let mut out = row()
        .key(format!("{id}-bar"))
        .gap(2.0)
        .px(2.0)
        .py(2.0)
        .radius(6.0)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted);
    for (emoji, name) in QUICK {
        out = out.child(
            Button::new(emoji)
                .variant(ButtonVariant::Ghost)
                .help(format!("React with {emoji}"))
                .on_press(move |st: &mut State, tx: &mut Tx| react(st, at, emoji.to_owned(), tx))
                .build(k)
                .key(format!("{id}-react-{name}"))
                .label(format!("React with {name}")),
        );
    }
    let tool = |glyph: &str, name: &str, key: &str| {
        Button::new(glyph)
            .variant(ButtonVariant::Ghost)
            .help(name)
            .build(k)
            .key(format!("{id}-{key}"))
            .label(name)
    };
    out.child(tool("☺+", "Add reaction", "add").on_press(move |st: &mut State| open_picker(st, at)))
        .child(
            tool("↩", "Reply in thread", "reply")
                .on_press(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        )
        .child(
            tool("↪", "Forward", "forward")
                .on_press(move |st: &mut State| st.acts.forwarding = Some(at)),
        )
        .child(
            tool("⋮", "More", "more")
                .on_layout(|st: &mut State, [x, y, _, h]: [f32; 4]| st.acts.more_at = [x, y + h])
                .on_press(move |st: &mut State| {
                    let point = st.acts.more_at;
                    drop(st.acts.swipe.open_context_menu(at, point));
                }),
        )
}

/// The chips under a post: each emoji and its count, tinted when the owner is among those who
/// reacted, naming them on hover. A press adds or takes away the owner's.
pub(super) fn chips(at: At, list: &[Reaction], k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let id = at.key();
    let mut out = row().key(format!("{id}-chips")).gap(4.0).pt(4.0);
    for (i, r) in list.iter().enumerate() {
        let mine = r.by.iter().any(|b| b == "owner");
        let names =
            r.by.iter()
                .map(|b| home::name(b))
                .collect::<Vec<_>>()
                .join(", ");
        let emoji = r.emoji.clone();
        let label = match mine {
            true => format!("{} {}, you reacted", r.emoji, r.by.len()),
            false => format!("{} {}", r.emoji, r.by.len()),
        };
        out = out.child(
            Button::new(format!("{} {}", r.emoji, r.by.len()))
                .variant(if mine {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Outline
                })
                .help(names)
                .on_press(move |st: &mut State, tx: &mut Tx| react(st, at, emoji.clone(), tx))
                .build(k)
                .key(format!("{id}-chip-{i}"))
                .label(label),
        );
    }
    Some(out)
}

/// What an action needs of a post: its console, words, writer's name, place and reactions.
struct Said {
    origin: String,
    words: String,
    name: String,
    place: String,
    title: String,
    reactions: Vec<Reaction>,
}

fn said(st: &State, at: At) -> Option<Said> {
    for s in st.open() {
        match s {
            Screen::Thread(t) if !at.entry && t.id == at.thread => {
                let Read::Ready(thread) = &t.read else {
                    continue;
                };
                let p = thread.posts.iter().find(|p| p.id == at.post)?;
                return Some(Said {
                    origin: t.origin.clone(),
                    words: p.text.clone(),
                    name: home::name(&p.sender),
                    place: super::thread::place_of(t, thread),
                    title: t.title.clone(),
                    reactions: p.reactions.clone(),
                });
            }
            Screen::Channel(c) if at.entry => {
                let Some(r) = c.rows.iter().find(|r| r.id == at.post) else {
                    continue;
                };
                return Some(Said {
                    origin: st.kept()?,
                    words: r.root_text.clone(),
                    name: home::name(r.from.as_deref().unwrap_or("owner")),
                    place: match &c.place {
                        Place::Channel(topics::Channel::Work(slug), _) => format!("#{slug}"),
                        p => p.title(),
                    },
                    title: r.title.clone(),
                    reactions: r.reactions.clone(),
                });
            }
            _ => {}
        }
    }
    None
}

/// Every post `post` drawn, in a thread or as an entry, shows `add` of the owner's `emoji`.
fn mark(st: &mut State, post: u64, emoji: &str, add: bool) {
    for (_, s) in &mut st.screens {
        match s {
            Screen::Thread(t) => {
                if let Read::Ready(thread) = &mut t.read {
                    for p in thread.posts.iter_mut().filter(|p| p.id == post) {
                        p.reactions = reactions::toggled(&p.reactions, emoji, add);
                    }
                }
            }
            Screen::Channel(c) => {
                for r in c.rows.iter_mut().filter(|r| r.id == post) {
                    r.reactions = reactions::toggled(&r.reactions, emoji, add);
                }
            }
            _ => {}
        }
    }
}

/// Adds the owner's `emoji` to the post, or takes it away when it is there: drawn at once, and
/// put back with the error when the write fails.
pub(super) fn react(st: &mut State, at: At, emoji: String, _: &mut Tx) {
    let Some(s) = said(st, at) else { return };
    let had = s
        .reactions
        .iter()
        .any(|r| r.emoji == emoji && r.by.iter().any(|b| b == "owner"));
    write(st, s.origin, at, emoji, !had);
}

fn write(st: &mut State, origin: String, at: At, emoji: String, add: bool) {
    mark(st, at.post, &emoji, add);
    let (post, sent, back) = (at.post, emoji.clone(), emoji.clone());
    let started = super::run(
        st,
        move |fetch| reactions::react(fetch, &origin, post, &sent, add),
        move |st, answer, tx| match answer {
            Ok(()) => {}
            Err(WriteError::SignIn) => {
                mark(st, post, &emoji, !add);
                super::signin::refused(
                    st,
                    Box::new(move |st, ok| {
                        if let (true, Some(origin)) = (ok, st.kept()) {
                            write(st, origin, at, emoji, add);
                        }
                    }),
                );
            }
            Err(e) => {
                mark(st, post, &emoji, !add);
                attach::notice(st, e.line(), tx);
            }
        },
    );
    if !started {
        mark(st, at.post, &back, !add);
    }
}

/// Reply in thread: on an entry it opens the thread with its box in focus; on a post it answers
/// that post (`reply_to`), keeping what the box holds.
pub(super) fn reply(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    if at.entry {
        let Some(s) = said(st, at) else { return };
        super::thread::open(st, s.origin, at.thread, s.title);
    } else {
        super::thread::answer(st, at.thread, at.post);
    }
    super::thread::focus_reply(st, tx);
}

/// Quote: the selected text goes into the box as a Markdown quote, and the reply answers its
/// post.
pub(super) fn quote_selected(st: &mut State, tx: &mut Tx) {
    close(st);
    let Some((at, words)) = st.acts.selected.take() else {
        return;
    };
    super::thread::add_quote(st, at.thread, at.post, &quote(&words));
    tx.clear_text_selection();
    super::thread::focus_reply(st, tx);
}

/// The words an action takes from a post: the selection in it, else all of it.
fn words(st: &State, at: At, s: &Said) -> String {
    match &st.acts.selected {
        Some((on, words)) if *on == at => words.clone(),
        _ => s.words.clone(),
    }
}

fn copy_text(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    if let Some(s) = said(st, at) {
        copy(st, words(st, at, &s), tx);
    }
}

/// Copy link: `#<post id>`, which links again wherever it is pasted into a post (app.md, Links in
/// a post).
fn copy_link(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    copy(st, format!("#{}", at.post), tx);
}

fn copy(st: &mut State, words: String, tx: &mut Tx) {
    #[cfg(test)]
    st.acts.copied.push(words.clone());
    let _ = st;
    tx.copy(words);
}

/// Share…: the system's sheet with the words as a quote and who said them where; no link.
fn share(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    let Some(s) = said(st, at) else { return };
    let shared = share_text(&words(st, at, &s), &s.name, &s.place);
    #[cfg(test)]
    st.acts.shared.push(shared.clone());
    tx.share(
        Share::new().text(shared),
        at.key(),
        |_: &mut State, _, _: &mut Tx| {},
    );
}

/// Closes the menu.
fn close(st: &mut State) {
    drop(st.acts.swipe.close_context_menu());
}

fn open_picker(st: &mut State, at: At) {
    close(st);
    st.acts.search = TextEdit::default();
    st.acts.picking = Some(at);
}

/// The menu, the emoji picker and the Forward picker, over the window.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if let Some(open) = st.acts.swipe.context_menu() {
        menu(st, open.id, open.point, k, layer);
    }
    if let Some(at) = st.acts.picking {
        picker(st, at, k, layer);
    }
    if let Some(at) = st.acts.forwarding {
        forward_picker(st, at, k, layer);
    }
}

/// The one menu: on the Mac Quote (with a selection in the post), Reply, Copy text, Copy link
/// and Share…; on the iPhone the reaction row over Reply, Forward, Copy text, Copy link and
/// Share….
fn menu(st: &State, at: At, [x, y]: [f32; 2], k: &Kit, layer: &mut Vec<El>) {
    let mut m = Menu::new("post-menu")
        .open(true)
        .at(x, y)
        .min_width(200.0)
        .on_close(close);
    if st.device.phone {
        let mut quick = row().key("post-menu-reactions").gap(4.0).px(4.0).py(4.0);
        for (emoji, name) in QUICK {
            quick = quick.child(
                Button::new(emoji)
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        close(st);
                        react(st, at, emoji.to_owned(), tx)
                    })
                    .build(k)
                    .key(format!("menu-react-{name}"))
                    .label(format!("React with {name}")),
            );
        }
        quick = quick.child(
            Button::new("☺+")
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| open_picker(st, at))
                .build(k)
                .key("menu-react-add")
                .label("Add reaction"),
        );
        m = m.custom(quick);
    } else if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        m = m.item(
            MenuItem::new("Quote")
                .key("menu-quote")
                .shortcut("Q")
                .on_select_tx(|st: &mut State, tx: &mut Tx| quote_selected(st, tx)),
        );
    }
    m = m.item(
        MenuItem::new("Reply")
            .key("menu-reply")
            .shortcut("R")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
    );
    if st.device.phone {
        m = m.item(MenuItem::new("Forward").key("menu-forward").on_select(
            move |st: &mut State| {
                close(st);
                st.acts.forwarding = Some(at);
            },
        ));
    }
    m = m
        .item(
            MenuItem::new("Copy text")
                .key("menu-copy")
                .shortcut("⌘C")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_text(st, at, tx)),
        )
        .item(
            MenuItem::new("Copy link")
                .key("menu-link")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_link(st, at, tx)),
        );
    if !st.device.phone {
        m = m.separator();
    }
    m.item(
        MenuItem::new("Share…")
            .key("menu-share")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| share(st, at, tx)),
    )
    .build_overlay(k, layer);
}

/// Add reaction: every emoji, found by its name.
fn picker(st: &State, at: At, k: &Kit, layer: &mut Vec<El>) {
    let found = super::emoji::find(&st.acts.search.text);
    let mut grid = row().key("emoji-grid").w_full().gap(2.0).wrap();
    for (emoji, name) in found {
        grid = grid.child(
            Button::new(emoji)
                .variant(ButtonVariant::Ghost)
                .help(name)
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    st.acts.picking = None;
                    react(st, at, emoji.to_owned(), tx)
                })
                .build(k)
                .key(format!("emoji-{name}"))
                .label(name),
        );
    }
    let body = rune::col()
        .w_full()
        .gap(8.0)
        .child(
            TextField::new("Search emoji", &st.acts.search)
                .placeholder("Search")
                .hide_label()
                .on_edit(|st: &mut State| &mut st.acts.search)
                .build(k)
                .key("emoji-search"),
        )
        .child(
            col()
                .child(grid)
                .scroll(rune::ScrollSpec::default())
                .key("emoji-scroll")
                .w_full()
                .max_h(280.0),
        );
    Dialog::new("emoji-picker", "Add reaction")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.acts.picking = None)
        .build(k, layer);
}

/// Forward: the channels and roles; a pick opens a new thread there with the post quoted and a
/// line linking it in the box, unsent.
fn forward_picker(st: &State, at: At, k: &Kit, layer: &mut Vec<El>) {
    let mut places = vec![(
        "General".to_owned(),
        Place::Channel(topics::Channel::General, "General".to_owned()),
    )];
    if let Some(nav) = home::nav_now(st) {
        for w in &nav.works {
            places.push((
                format!("#{}", w.slug),
                Place::Channel(topics::Channel::Work(w.slug.clone()), w.name.clone()),
            ));
        }
        let mut roles: Vec<&String> = nav.direct.iter().map(|d| &d.role).collect();
        roles.extend(nav.roles.keys());
        roles.sort();
        roles.dedup();
        for role in roles {
            places.push((home::name(role), Place::Role(role.clone())));
        }
    }
    let mut list = rune::col().key("forward-list").w_full().gap(2.0);
    for (i, (shown, place)) in places.into_iter().enumerate() {
        list = list.child(
            Button::new(shown)
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| forward(st, at, place.clone()))
                .build(k)
                .key(format!("forward-{i}"))
                .w_full(),
        );
    }
    Dialog::new("forward-picker", "Forward to")
        .open(true)
        .width(320.0)
        .fit()
        .child(
            col()
                .child(list)
                .scroll(rune::ScrollSpec::default())
                .w_full()
                .max_h(360.0),
        )
        .on_close(|st: &mut State| st.acts.forwarding = None)
        .build(k, layer);
}

fn forward(st: &mut State, at: At, place: Place) {
    st.acts.forwarding = None;
    let Some(s) = said(st, at) else { return };
    let line = forwarded(
        &quote(&words(st, at, &s)),
        &s.name,
        &s.place,
        &link(&s.origin, at.thread, at.post),
    );
    if st.width.get() < super::WIDE && matches!(st.top(), Screen::Thread(_)) {
        super::back(st);
    }
    super::channel::open_bare(st, place);
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s {
            c.draft.append(&line);
        }
    }
}

/// The most a quote takes of the box, in bytes.
const QUOTE_CAP: usize = 2000;

/// `words` as a Markdown quote: each line after `> `, then an empty line. Over 2,000 bytes it
/// is cut at the last line end that leaves room for `> …`, else at the last whole character.
pub fn quote(words: &str) -> String {
    let mut out = String::new();
    for line in words.trim_end_matches('\n').lines() {
        let next = format!("> {line}\n");
        if out.len() + next.len() + "> …\n".len() > QUOTE_CAP {
            if out.is_empty() {
                let room = QUOTE_CAP - "> …\n".len() - 3;
                let mut end = room.min(next.len() - 1);
                while !next.is_char_boundary(end) {
                    end -= 1;
                }
                out.push_str(&next[..end]);
                out.push('\n');
            }
            out.push_str("> …\n");
            break;
        }
        out.push_str(&next);
    }
    out.push('\n');
    out
}

/// What Share… hands the system: the quote, then who said it and where.
pub fn share_text(words: &str, name: &str, place: &str) -> String {
    format!("{}— {name}, in {place}", quote(words))
}

/// A post's address in the console.
pub fn link(origin: &str, thread: u64, post: u64) -> String {
    format!("{origin}/#inbox/topic/{thread}/post/{post}")
}

/// The box Forward fills: the quote, an empty line, and the line that links the original.
pub fn forwarded(quote: &str, name: &str, place: &str, link: &str) -> String {
    format!("{quote}[Forwarded from {name} in {place}]({link})")
}

#[cfg(test)]
mod tests;
