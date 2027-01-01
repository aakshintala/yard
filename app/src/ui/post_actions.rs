//! A post's actions (console-api.md, Screens, "A post's actions", "Reactions" and "Quoting a
//! part of a post"), on a post in a thread, on a channel entry's root and on a message of a
//! Direct conversation: the hover bar on the Mac, the swipe to reply over Rune's `SwipeRow` (the
//! gesture is the app's, shared with Needs you's swipe to dismiss: it commits at `SWIPE_COMMIT`
//! points or on a flick), the row's one menu a long press, a right click and the menu key open
//! (on the iPhone the post lifted with the reaction pill above it and the menu under it), the
//! reaction chips, Quote, Share and Forward.

mod destinations;
mod sheet;
mod swipe;
mod words;
use destinations::ask_forward;
pub(super) use destinations::destinations;
use sheet::{close, open_picker};
pub(super) use sheet::{layer, sheet_row};
use swipe::swipe_to_reply;
pub(super) use swipe::{SWIPE_COMMIT, swipe_commit, swipe_commits, swipe_haptic};
pub(crate) use words::{forwarded, link, quote, share_text};

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[cfg(not(target_os = "linux"))]
use rune::Share;
use rune::{
    Cx, Drag, El, Haptic, ImpactStrength, Phase, PointerPress, TextEdit, Tx, col, el, row, text,
};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, Dialog, IconButton, IconButtonVariant, Kit, Markdown, Menu,
    MenuItem, SwipeAction, SwipeEvent, SwipeRow, SwipeSide, SwipeState, TextField, over,
};

use super::channel::Place;
use super::destination_picker::{self, Choice, Picker, Sign};
use super::thread::Read;
use super::{Screen, State, attach, home, image};
use crate::client::picture::WriteError;
use crate::client::reactions::{self, Reaction};
use crate::client::topics;

/// A post an action is on: a post in thread `thread`, or a channel entry's root, whose post is
/// the thread's own id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct At {
    pub(crate) thread: u64,
    pub(crate) post: u64,
    pub(crate) entry: bool,
    /// The root of a thread that is not Direct, which has no Reply (`Thread::is_root`).
    pub(crate) root: bool,
    /// A message of a role's standing topic, drawn on the role's page (app.md, Direct): Reply
    /// opens a thread rooted at it (D-998-1), as does Quote.
    pub(crate) direct: bool,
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
pub(crate) struct Acts {
    /// The swipe of each row and the one whose menu is open.
    pub(crate) swipe: SwipeState<At>,
    /// The post under the pointer.
    hover: Option<At>,
    /// The post focus is in.
    focus: Option<At>,
    /// The text the owner has selected inside one post.
    pub(super) selected: Option<(At, String)>,
    /// The reactions being written, by post and emoji, each with the state the owner has since
    /// tapped it to: it is written when the write in flight lands, so the writes reach the
    /// console in the order of the taps.
    writing: HashMap<(u64, String), Option<bool>>,
    /// The Direct message on the iPhone whose text is shown to select (Select text in the sheet).
    selecting: Option<At>,
    /// The post the emoji picker is open for, and its search.
    picking: Option<At>,
    search: TextEdit,
    /// The post the Forward picker is open for.
    pub(super) forwarding: Option<At>,
    /// Where the hover bar's More was last laid out: its menu opens under it.
    more_at: [f32; 2],
    /// A thread's ⋯ menu and its dialogs.
    pub(super) thread: super::thread::menu::ThreadMenu,
    /// The file the owner asked to remove, until its question is answered (`image/remove.rs`).
    pub(crate) removing: Option<crate::ui::image::remove::Removing>,
    /// The file whose press opened the menu now open, if any (`image/remove.rs`).
    pub(crate) file_press: Option<crate::ui::image::remove::Pressed>,
    /// What was shared and copied, for tests: Rune keeps its own records to itself.
    #[cfg(test)]
    pub(crate) shared: Vec<String>,
    #[cfg(test)]
    pub(crate) copied: Vec<String>,
}

impl Acts {
    pub(crate) fn new() -> Acts {
        Acts {
            swipe: SwipeState::new(),
            hover: None,
            focus: None,
            selected: None,
            writing: HashMap::new(),
            selecting: None,
            picking: None,
            search: TextEdit::default(),
            forwarding: None,
            more_at: [0.0, 0.0],
            thread: Default::default(),
            removing: None,
            file_press: None,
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
    phone: bool,
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::new(Shown {
        swipe: SwipeState::new(),
        hover: None,
        focus: None,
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
            phone: st.device.phone,
        }
    });
}

/// True on the iPhone, where a Direct message's text is not selectable until Select text.
pub(super) fn phone() -> bool {
    SHOWN.with(|s| s.borrow().phone)
}

/// Says which device a part drawn on its own, with no app around it, is on.
#[cfg(test)]
pub(super) fn set_phone(phone: bool) {
    SHOWN.with(|s| s.borrow_mut().phone = phone);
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

/// How tall the Quote button stands, and the gap between it and the selection.
const QUOTE_H: f32 = 32.0;
const QUOTE_GAP: f32 = 4.0;

/// The reactions any button offers in one press.
const QUICK: [(&str, &str); 3] = [("+1", "+1"), ("👍", "thumbs up"), ("👀", "eyes")];

/// `child`, a post or an entry, in Rune's swipe row: a swipe right replies, and a long press, a
/// right click and the menu key open its menu. On the Mac the hover bar shows over its top
/// right while the pointer or focus is on it.
pub(super) fn wrap(at: At, label: String, child: El, k: &Kit) -> El {
    SHOWN.with(|s| {
        let s = s.borrow();
        let child = match at.root {
            false => swipe_to_reply(at, child),
            true => child,
        };
        let mut swipe = SwipeRow::new(at.key(), at, &s.swipe, child);
        // A post's own Reply is the swipe's tray, its accessibility action and the menu's
        // anchor; the swipe itself is `swipe_to_reply`'s, which claims the drag first. A root
        // with no Reply has no action, and Rune's row still opens its menu.
        if !at.root {
            swipe = swipe
                .leading(
                    SwipeAction::new("reply", "Reply")
                        .on_trigger_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
                )
                .leading_full_swipe(false);
        }
        let swipe = swipe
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
            // Over the post's top-right corner, half above it: it takes no row.
            // The strip it sits in spans the post and holds the pill at its right; at a large text
            // size the pill wraps its buttons to the strip's width instead of running off it.
            out = out
                .fill(k.c.layer_01)
                .child(row().justify_end().child(bar(at, k)).pin(
                    Some(8.0),
                    Some(-BAR_H / 2.0),
                    Some(8.0),
                    None,
                ));
        }
        out
    })
}

/// How tall the Mac's hover bar stands, and each of its buttons: a pill (app.md, Thread and post
/// controls).
const BAR_H: f32 = 28.0;
const BAR_TARGET: f32 = 24.0;
/// How tall the iPhone's reaction pill stands, each button a touch target as tall, and the gap
/// between it, the post and the menu.
const PILL_H: f32 = 44.0;
const PILL_GAP: f32 = 8.0;
const MENU_PAD: f32 = 6.0;

/// A pill: one row of buttons `h` points tall, its corners half its height, with a hairline border
/// and a soft shadow.
fn pill(key: String, h: f32, k: &Kit) -> El {
    row()
        .key(key)
        .center_y()
        .gap(2.0)
        .px(4.0)
        .min_h(h)
        .radius(h / 2.0)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted)
        .shadow(2.0, 8.0, k.c.text_base.alpha(0.12))
}

/// A pill's button, `size` points tall and at least as wide.
fn pill_button(b: Button, size: f32, k: &Kit) -> El {
    b.variant(ButtonVariant::Ghost)
        .build(k)
        .min_h(size)
        .min_w(size)
        .radius(size / 2.0)
}

/// The hover bar: the three quick reactions, Add reaction, Reply in thread, Forward and More.
fn bar(at: At, k: &Kit) -> El {
    let id = at.key();
    let mut out = pill(format!("{id}-bar"), BAR_H, k)
        .px(2.0)
        .flex_wrap()
        .shrink();
    for (emoji, name) in QUICK {
        out = out.child(
            pill_button(
                Button::new(emoji)
                    .help(format!("React with {emoji}"))
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        react(st, at, emoji.to_owned(), tx)
                    }),
                BAR_TARGET,
                k,
            )
            .key(format!("{id}-react-{name}"))
            .label(format!("React with {name}")),
        );
    }
    let tool = |svg: &'static rune::Icon, name: &str, key: &str| {
        super::icons::glyph(svg, name)
            .side(BAR_TARGET)
            .build(k)
            .radius(BAR_TARGET / 2.0)
            .key(format!("{id}-{key}"))
            .label(name)
    };
    out = out.child(
        tool(&super::icons::REACT, "Add reaction", "add")
            .on_press(move |st: &mut State| open_picker(st, at)),
    );
    if !at.root {
        out = out.child(
            tool(&super::icons::REPLY, "Reply in thread", "reply")
                .on_press(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        );
    }
    out.child(
        tool(&super::icons::FORWARD, "Forward", "forward")
            .on_press(move |st: &mut State, tx: &mut Tx| ask_forward(st, at, tx)),
    )
    .child(
        tool(&super::icons::MORE_DOWN, "More", "more")
            .on_layout(|st: &mut State, [x, y, _, h]: [f32; 4]| st.acts.more_at = [x, y + h])
            .on_press(move |st: &mut State| {
                let point = st.acts.more_at;
                drop(st.acts.swipe.open_context_menu(at, point));
            }),
    )
}

/// A radius no chip reaches, so the renderer clamps it to half each chip's own height. The kit's
/// button grows with the text size, so a fixed radius of half the default height would stop
/// being half the height at a larger size.
const PILL: f32 = 999.0;

/// The chips under a post: each emoji and its count, tinted when the owner is among those who
/// reacted, naming them on hover. A press adds or takes away the owner's. Each is a pill with a
/// hairline border, and they wrap onto a second line rather than run off the post.
pub(super) fn chips(at: At, list: &[Reaction], k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let id = at.key();
    let mut out = row()
        .key(format!("{id}-chips"))
        .gap(4.0)
        .pt(4.0)
        .flex_wrap();
    let border = k.c.border_muted;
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
                // The tinted chip has no ring of its own; both get the same hairline border.
                .skin_with(move |s| ButtonSkin {
                    ring: Some((1.0, border)),
                    ..s
                })
                .help(names)
                .on_press(move |st: &mut State, tx: &mut Tx| react(st, at, emoji.clone(), tx))
                .build(k)
                .radius(PILL)
                .key(format!("{id}-chip-{i}"))
                .label(label),
        );
    }
    Some(out)
}

/// What an action needs of a post: its console, words, writer's name, place and reactions.
pub(super) struct Said {
    origin: String,
    words: String,
    name: String,
    place: String,
    /// The writer and the place as stored text names them: by id, so that a later change of a
    /// display name leaves no old name in it (console-api.md, Role names).
    forwarded: [String; 2],
    title: String,
    reactions: Vec<Reaction>,
    /// `words` is the start of a longer post: the topics read cuts an entry's root at 600 bytes.
    cut: bool,
    /// The post an entry's text is from, when its read names one (`Row::text_post`).
    text_post: Option<u64>,
    /// Edit is offered: the owner's post, not one the app can tell is protected.
    editable: bool,
    /// The post's files, which its menu may remove one of (`image/remove.rs`).
    files: Vec<crate::client::files::File>,
}

/// A place's title as stored text writes it: a role by its id.
fn stored_title(place: &Place) -> String {
    match place {
        Place::Role(role) => home::id_name(role),
        p => p.title(),
    }
}

fn said(st: &State, at: At) -> Option<Said> {
    for s in st.open_conversations() {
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
                    forwarded: [
                        home::id_name(&p.sender),
                        match thread.direct_role().filter(|_| thread.work.is_none()) {
                            Some(role) => home::id_name(role),
                            None => super::thread::place_of(t, thread),
                        },
                    ],
                    title: t.title.clone(),
                    reactions: p.reactions.clone(),
                    cut: false,
                    text_post: None,
                    editable: super::thread::edit::editable(p),
                    files: p.files.clone(),
                });
            }
            Screen::Channel(c) if at.direct && c.standing == Some(at.thread) => {
                let Some(p) = c.messages.iter().find(|p| p.id == at.post) else {
                    continue;
                };
                return Some(Said {
                    origin: st.kept()?,
                    words: p.text.clone(),
                    name: home::name(&p.sender),
                    place: c.place.title(),
                    forwarded: [home::id_name(&p.sender), stored_title(&c.place)],
                    title: super::channel::direct::title(p),
                    reactions: p.reactions.clone(),
                    cut: false,
                    text_post: None,
                    editable: super::thread::edit::editable(p),
                    files: p.files.clone(),
                });
            }
            // A message of a standing topic that has a thread is drawn as an entry (D-998-1).
            Screen::Channel(c)
                if at.entry && c.standing.is_some() && !c.rows.iter().any(|r| r.id == at.post) =>
            {
                let Some(p) = c.messages.iter().find(|p| p.id == at.post) else {
                    continue;
                };
                return Some(Said {
                    origin: st.kept()?,
                    words: p.text.clone(),
                    name: home::name(&p.sender),
                    place: c.place.title(),
                    forwarded: [home::id_name(&p.sender), stored_title(&c.place)],
                    title: super::channel::direct::title(p),
                    reactions: p.reactions.clone(),
                    cut: false,
                    text_post: None,
                    editable: super::thread::edit::editable(p),
                    files: p.files.clone(),
                });
            }
            Screen::Channel(c) if at.entry => {
                let Some(r) = c.rows.iter().find(|r| r.id == at.post) else {
                    continue;
                };
                return Some(Said {
                    origin: st.kept()?,
                    words: r.root_text.clone(),
                    name: home::name(r.text_sender()),
                    forwarded: [
                        home::id_name(r.text_sender()),
                        match &c.place {
                            Place::Channel(topics::Channel::Work(slug), _) => format!("#{slug}"),
                            p => stored_title(p),
                        },
                    ],
                    place: match &c.place {
                        Place::Channel(topics::Channel::Work(slug), _) => format!("#{slug}"),
                        p => p.title(),
                    },
                    title: r.title.clone(),
                    reactions: r.reactions.clone(),
                    cut: r.root_more,
                    text_post: r.text_post(),
                    // Editing follows the root, of which an entry's read has who wrote it and,
                    // but on a stand-up, its text.
                    editable: r.from.as_deref().unwrap_or("owner") == "owner"
                        && !super::thread::edit::ratified(&r.root_text),
                    files: r.root_files.clone(),
                });
            }
            _ => {}
        }
    }
    None
}

/// Every post `post` drawn, in a thread, as an entry or as a Direct message, shows `add` of the owner's `emoji`.
fn mark(st: &mut State, post: u64, emoji: &str, add: bool) {
    for (_, s) in st.conversation_screens_mut() {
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
                for p in c.messages.iter_mut().filter(|p| p.id == post) {
                    p.reactions = reactions::toggled(&p.reactions, emoji, add);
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

/// Shows the owner's `emoji` on the post as `add` and writes it. While a write of that reaction
/// is in flight a tap is drawn at once and waits: the write goes when the one before lands, so
/// the console ends where the last tap left it.
fn write(st: &mut State, origin: String, at: At, emoji: String, add: bool) {
    mark(st, at.post, &emoji, add);
    match st.acts.writing.get_mut(&(at.post, emoji.clone())) {
        Some(wanted) => *wanted = Some(add),
        None => send(st, origin, at, emoji, add),
    }
}

/// Writes the reaction, put back with the error when the write fails.
fn send(st: &mut State, origin: String, at: At, emoji: String, add: bool) {
    let key = (at.post, emoji.clone());
    st.acts.writing.insert(key.clone(), None);
    let (post, sent, back, next_origin) = (at.post, emoji.clone(), emoji.clone(), origin.clone());
    let started = super::run(
        st,
        move |fetch| reactions::react(fetch, &origin, post, &sent, add),
        move |st, answer, tx| {
            let wanted = st.acts.writing.remove(&key).flatten();
            match answer {
                Ok(()) => {
                    if let Some(next) = wanted.filter(|next| *next != add) {
                        send(st, next_origin, at, emoji, next);
                    }
                }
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
            }
        },
    );
    if !started {
        st.acts.writing.remove(&(at.post, back.clone()));
        mark(st, at.post, &back, !add);
    }
}

/// Reply in thread: on an entry it opens the thread with its box in focus; on a post it answers
/// that post (`reply_to`), keeping what the box holds. On a Direct message it opens the thread
/// rooted at it, as on an entry (D-998-1).
pub(super) fn reply(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    if at.entry || at.direct {
        let Some(s) = said(st, at) else { return };
        let id = if at.direct { at.post } else { at.thread };
        super::thread::open(st, s.origin, id, s.title);
    } else if !super::thread::edit::blocked(st, at.thread, tx) {
        super::thread::answer(st, at.thread, at.post);
    }
    super::thread::focus_reply(st, tx);
}

/// Edit: the post's thread's box takes its text. On an entry or a Direct message the thread
/// opens first, as on Reply (app.md, Editing a post).
fn edit(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    if at.entry || at.direct {
        let Some(s) = said(st, at) else { return };
        let id = if at.direct { at.post } else { at.thread };
        super::thread::open(st, s.origin, id, s.title);
        super::thread::edit_when_read(st, id, at.post, tx);
    } else {
        super::thread::edit::begin(st, at.thread, at.post, tx);
    }
}

/// Quote: the selected text goes into the box as a Markdown quote, and the reply answers its
/// post.
pub(super) fn quote_selected(st: &mut State, tx: &mut Tx) {
    close(st);
    st.acts.selecting = None;
    let Some((at, words)) = st.acts.selected.take() else {
        return;
    };
    let id = if at.entry || at.direct {
        let Some(s) = said(st, at) else {
            tx.clear_text_selection();
            return;
        };
        let id = if at.direct { at.post } else { at.thread };
        super::thread::open(st, s.origin, id, s.title);
        id
    } else {
        at.thread
    };
    if super::thread::edit::blocked(st, id, tx) {
        tx.clear_text_selection();
        return super::thread::focus_reply(st, tx);
    }
    super::thread::add_quote(st, id, at.post, &quote(&words));
    tx.clear_text_selection();
    super::thread::focus_reply(st, tx);
}

/// Hands `act` the post's words: the selection in it, else all of it. An entry's root is cut at
/// 600 bytes in the topics read (`root_more`), so then the thread is read first for the whole.
fn with_words(
    st: &mut State,
    at: At,
    tx: &mut Tx,
    act: impl FnOnce(&mut State, Said, String, &mut Tx) + Send + 'static,
) {
    close(st);
    let Some(s) = said(st, at) else { return };
    let selected = match &st.acts.selected {
        Some((on, words)) if *on == at => Some(words.clone()),
        _ => None,
    };
    match selected {
        Some(words) => act(st, s, words, tx),
        None => read_whole(st, s, at, tx, act),
    }
}

/// Hands `act` all of the post's words, whatever is selected.
pub(super) fn whole_words(
    st: &mut State,
    at: At,
    tx: &mut Tx,
    act: impl FnOnce(&mut State, Said, String, &mut Tx) + Send + 'static,
) {
    let Some(s) = said(st, at) else { return };
    read_whole(st, s, at, tx, act);
}

fn read_whole(
    st: &mut State,
    s: Said,
    at: At,
    tx: &mut Tx,
    act: impl FnOnce(&mut State, Said, String, &mut Tx) + Send + 'static,
) {
    if !s.cut {
        let words = s.words.clone();
        return act(st, s, words, tx);
    }
    let (origin, id, post) = (s.origin.clone(), at.thread, at.post);
    let started = super::run(
        st,
        move |fetch| crate::client::thread::get(fetch, &origin, id),
        move |st, answer, tx| match answer.ok().and_then(|t| match at.entry {
            // An entry's text is not always its root's (a stand-up's summary).
            true => t.entry_post(s.text_post),
            false => t.posts.into_iter().find(|p| p.id == post),
        }) {
            Some(p) => act(st, s, p.text, tx),
            None => attach::notice(st, "Could not read the whole post", tx),
        },
    );
    if !started {
        attach::notice(st, "Could not read the whole post", tx);
    }
}

fn copy_text(st: &mut State, at: At, tx: &mut Tx) {
    with_words(st, at, tx, |st, _, words, tx| copy(st, words, tx));
}

/// Copy link: `#<post id>`, which links again wherever it is pasted into a post (app.md, Links in
/// a post).
fn copy_link(st: &mut State, at: At, tx: &mut Tx) {
    close(st);
    copy(st, format!("#{}", at.post), tx);
}

pub(super) fn copy(st: &mut State, words: String, tx: &mut Tx) {
    #[cfg(test)]
    st.acts.copied.push(words.clone());
    let _ = st;
    tx.copy(words);
}

/// Share…: the system's sheet with the words as a quote and who said them where; no link.
fn share(st: &mut State, at: At, tx: &mut Tx) {
    with_words(st, at, tx, move |st, s, words, tx| {
        let shared = share_text(&words, &s.name, &s.place);
        #[cfg(test)]
        st.acts.shared.push(shared.clone());
        #[cfg(target_os = "linux")]
        {
            tx.copy(shared);
            attach::notice(st, "Copied", tx);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = st;
            tx.share(
                Share::new().text(shared),
                at.key(),
                |_: &mut State, _, _: &mut Tx| {},
            );
        }
    });
}

#[cfg(test)]
mod tests;
