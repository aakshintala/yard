//! A post's actions (console-api.md, Screens, "A post's actions", "Reactions" and "Quoting a
//! part of a post"), on a post in a thread, on a channel entry's root and on a message of a
//! Direct conversation: the hover bar on the Mac, the swipe to reply over Rune's `SwipeRow` (the
//! gesture is the app's, shared with Needs you's swipe to dismiss: it commits at `SWIPE_COMMIT`
//! points or on a flick), the row's one menu a long press, a right click and the menu key open
//! (on the iPhone the post lifted with the reaction pill above it and the menu under it), the
//! reaction chips, Quote, Share and Forward.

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
    draft_emoji: Option<super::attach::Target>,
    pub(super) search: TextEdit,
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
            draft_emoji: None,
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

/// Quote, floating beside the selection (`Cx::selection_rects`, in window points): just below its
/// last line on the iPhone, above its first on the Mac. A press leaves the selection as it is.
fn quote_float(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    if st.acts.selecting.is_some() {
        return;
    }
    let Some((at, _)) = &st.acts.selected else {
        return;
    };
    let rects = cx.selection_rects();
    let (Some(first), Some(last)) = (rects.first(), rects.last()) else {
        return;
    };
    // The boxes are not clipped to the scroll: a selection scrolled out of sight offers none.
    let high = cx.window_size().1;
    if last[1] + last[3] < 0.0 || first[1] > high {
        return;
    }
    let (x, y) = match st.device.phone {
        true => (last[0], last[1] + last[3] + QUOTE_GAP),
        false => (first[0], (first[1] - QUOTE_H - QUOTE_GAP).max(0.0)),
    };
    // It floats over the post's text, so its fill is opaque and its hover and press tints are
    // laid over that fill. It has no hint: one would open over the selected lines.
    let fill = k.c.layer_01;
    let skin = ButtonSkin::for_variant(k, ButtonVariant::Outline);
    let skin = skin
        .fill(fill)
        .hover(over(k.c.hover, fill))
        .pressed(over(k.c.pressed, fill));
    layer.push(
        Button::new("Quote")
            .skin(skin)
            .on_press(|st: &mut State, tx: &mut Tx| quote_selected(st, tx))
            .build(k)
            .description("Quote the selection in the reply")
            .key(format!("quote-{}", at.post))
            .keeps_text_selection()
            .pin(Some(x), Some(y), None, None),
    );
}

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

/// Points a finger travels right for the swipe to reply: the haptic fires there, and a release
/// past it replies (app.md, Thread and post controls; D-1017-1).
pub(super) const SWIPE_COMMIT: f32 = 64.0;
/// A release moving right at this many points a second replies whatever the distance (a flick)…
pub(super) const SWIPE_FLICK_SPEED: f32 = 600.0;
/// …once the finger has travelled this far right.
pub(super) const SWIPE_FLICK_MIN: f32 = 16.0;

/// Whether a release `travel` points along a swipe's way, moving that way at `speed` points a
/// second, commits it: past [`SWIPE_COMMIT`], or a flick (D-1017-1). Needs you's swipe left to
/// dismiss, the finger's and the Mac trackpad's, commits by the same test (D-1145-1).
pub(super) fn swipe_commits(travel: f32, speed: f32) -> bool {
    travel >= SWIPE_COMMIT || (travel >= SWIPE_FLICK_MIN && speed >= SWIPE_FLICK_SPEED)
}

/// The haptic a swipe gives where it commits.
pub(super) fn swipe_haptic(tx: &mut Tx) {
    tx.haptic(Haptic::Impact(ImpactStrength::Medium));
}

/// The swipe right to reply on the iPhone, in place of Rune's full swipe, which commits only past
/// a share of the row's width and never on a flick. Its long press opens the row's menu.
fn swipe_to_reply(at: At, child: El) -> El {
    fn acts(st: &mut State) -> &mut SwipeState<At> {
        &mut st.acts.swipe
    }
    let reply_to = move |st: &mut State, tx: &mut Tx| reply(st, at, tx);
    swipe_commit(child, at, SwipeSide::Leading, acts, reply_to)
        // A held finger is a secondary press on the element that owns the touch, now this one:
        // it opens the row's menu as Rune's row would.
        .on_secondary_press(move |st: &mut State, p: PointerPress, _: &mut Tx| {
            drop(st.acts.swipe.open_context_menu(at, [p.x, p.y]));
        })
}

/// A finger's swipe that commits in one motion, around `child`, the row of Rune's `SwipeRow`
/// `id` bound to `swipe`: right for `SwipeSide::Leading` (swipe to reply), left for
/// `SwipeSide::Trailing` (Needs you's Dismiss, D-1145-1). It claims a finger's horizontal drag
/// before Rune's row does, so a mouse and a mostly vertical drag (the list's scroll) are left as
/// they were. While the finger moves the row slides open by as much, showing the side's action
/// under it; a release that [`swipe_commits`] runs `commit`, and any other springs back with
/// nothing done. The drag counts only while horizontal, travel at least twice as wide as tall.
/// `Drag::data` holds 1 while past the commit point, so the haptic fires once there.
pub(super) fn swipe_commit<Id: Clone + PartialEq + 'static>(
    child: El,
    id: Id,
    side: SwipeSide,
    swipe: fn(&mut State) -> &mut SwipeState<Id>,
    commit: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    // Physical, not logical: a swipe to reply is a finger moving right in any layout direction
    // (D-1017-1), and a swipe to dismiss one moving left.
    let way = match side {
        SwipeSide::Leading => 1.0,
        SwipeSide::Trailing => -1.0,
    };
    el().w_full()
        .min_w(0.0)
        .child(child)
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .drag_threshold(f32::INFINITY)
        .on_drag(move |st: &mut State, d: &mut Drag, tx: &mut Tx| {
            if !d.touch() {
                return;
            }
            let travel = way * d.dx;
            let level = d.dx.abs() >= 2.0 * d.dy.abs();
            match d.phase {
                Phase::Down => d.data = 0.0,
                Phase::Move => {
                    let open = if level {
                        travel.clamp(0.0, d.w.max(0.0))
                    } else {
                        0.0
                    };
                    let row = swipe(st);
                    drop(match open > 0.0 {
                        true => row.step(SwipeEvent::Open {
                            id: id.clone(),
                            side,
                            width: open,
                        }),
                        false => row.close_row(id.clone()),
                    });
                    let past = level && travel >= SWIPE_COMMIT;
                    if past && d.data == 0.0 {
                        swipe_haptic(tx);
                    }
                    d.data = if past { 1.0 } else { 0.0 };
                }
                Phase::Up => {
                    drop(swipe(st).close_row(id.clone()));
                    let speed = way * d.velocity()[0];
                    if !d.cancelled() && level && swipe_commits(travel, speed) {
                        if d.data == 0.0 {
                            swipe_haptic(tx);
                        }
                        commit(st, tx);
                    }
                }
            }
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

/// Closes the menu.
fn close(st: &mut State) {
    drop(st.acts.swipe.close_context_menu());
    st.acts.file_press = None;
}

fn open_picker(st: &mut State, at: At) {
    close(st);
    st.acts.search = TextEdit::default();
    st.acts.picking = Some(at);
}

pub(super) fn open_draft_emoji(st: &mut State, to: super::attach::Target) {
    st.acts.search = TextEdit::default();
    st.acts.draft_emoji = Some(to);
}

/// The menu, the emoji picker and the Forward picker, over the window.
pub(super) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    if let Some(at) = st.acts.selecting {
        select_view(st, at, k, cx, layer);
    }
    quote_float(st, k, cx, layer);
    if let Some(open) = st.acts.swipe.context_menu() {
        let pressed = pressed_file(st, open.id, open.point);
        match st.device.phone {
            true => lifted(st, open.id, pressed, k, cx, layer),
            false => menu(st, open.id, open.point, pressed, k, layer),
        }
    }
    if let Some(at) = st.acts.picking {
        picker(st, Some(at), None, k, layer);
    }
    if let Some(to) = st.acts.draft_emoji {
        picker(st, None, Some(to), k, layer);
    }
    image::remove::dialog(st, k, layer);
}

/// The file the menu at `point` was opened for, when a press on it (or the menu key with it
/// focused) opened the menu. The menu of the More tool (at `more_at`) names no file.
fn pressed_file(st: &State, at: At, point: [f32; 2]) -> Option<image::remove::Removing> {
    if point == st.acts.more_at {
        return None;
    }
    let s = said(st, at)?;
    image::remove::pressed(st, at, point, &s.files)
}

/// The one menu on the Mac: Quote (with a selection in the post), Reply, Edit (on a post that
/// offers it), Copy text, Copy link, Put on shelf and Share….
/// What a channel entry's or a Direct message's menu knows of its thread: the thread, whether it
/// is unread, and its newest post where the page says.
fn listed(st: &State, at: At) -> Option<(u64, bool, Option<u64>)> {
    if !(at.entry || at.direct) {
        return None;
    }
    st.open_conversations().find_map(|s| {
        let Screen::Channel(c) = s else {
            return None;
        };
        if at.direct {
            // A message with no thread: it is its own newest post.
            return (c.standing == Some(at.thread))
                .then(|| (at.post, c.unread_marks.contains(&at.post), Some(at.post)));
        }
        match c.rows.iter().find(|r| r.id == at.post) {
            Some(r) => Some((r.id, r.unread || r.marked, r.last_id)),
            None => c
                .threads
                .iter()
                .find(|t| t.root == at.post)
                .map(|t| (t.root, t.unread > 0 || t.marked, None)),
        }
    })
}

/// Mark unread, or Mark read on a thread that is unread, where the menu is a list row's.
fn read_item(st: &State, at: At) -> Option<MenuItem> {
    let (id, unread, post) = listed(st, at)?;
    Some(match unread {
        true => MenuItem::new("Mark read")
            .key("menu-read")
            .on_select(move |st: &mut State| {
                close(st);
                super::thread::menu::mark_read_listed(st, id, post);
            }),
        false => {
            MenuItem::new("Mark unread")
                .key("menu-unread")
                .on_select(move |st: &mut State| {
                    close(st);
                    super::thread::menu::mark_unread(st, id);
                })
        }
    })
}

fn menu(
    st: &State,
    at: At,
    [x, y]: [f32; 2],
    pressed: Option<image::remove::Removing>,
    k: &Kit,
    layer: &mut Vec<El>,
) {
    let mut m = Menu::new("post-menu")
        .open(true)
        .at(x, y)
        .min_width(200.0)
        .on_close(close);
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        m = m.item(
            MenuItem::new("Quote")
                .key("menu-quote")
                .shortcut(super::shortcut::label("Q"))
                .on_select_tx(|st: &mut State, tx: &mut Tx| quote_selected(st, tx)),
        );
    }
    if !at.root {
        m = m.item(
            MenuItem::new("Reply")
                .key("menu-reply")
                .shortcut(super::shortcut::label("R"))
                .on_select_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        );
    }
    if offers_edit(st, at) {
        m = m.item(
            MenuItem::new("Edit")
                .key("menu-edit")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| edit(st, at, tx)),
        );
    }
    if let Some(item) = read_item(st, at) {
        m = m.item(item);
    }
    m = m
        .item(MenuItem::new("Forward").key("menu-forward").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                close(st);
                ask_forward(st, at, tx);
            },
        ))
        .item(
            MenuItem::new("Copy text")
                .key("menu-copy")
                .shortcut(super::shortcut::label("⌘C"))
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_text(st, at, tx)),
        )
        .item(
            MenuItem::new("Copy link")
                .key("menu-link")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_link(st, at, tx)),
        );
    if offers_shelf(st, at) {
        m = m.item(
            MenuItem::new("Put on shelf")
                .key("menu-shelf")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| put_on_shelf(st, at, tx)),
        );
    }
    m = m.separator().item(
        MenuItem::new("Share…")
            .key("menu-share")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| share(st, at, tx)),
    );
    if let Some(r) = pressed {
        m = m.separator().item(image::remove::item(r));
    }
    m.build_overlay(k, layer);
}

/// Whether the post offers "Put on shelf": it has a web link, or it is an entry's root cut short
/// (`Said::cut`), whose whole text may hold one past the cut.
fn offers_shelf(st: &State, at: At) -> bool {
    said(st, at).is_some_and(|s| s.cut || !super::shelf::links(&s.words).is_empty())
}

fn offers_edit(st: &State, at: At) -> bool {
    said(st, at).is_some_and(|s| s.editable)
}

/// "Put on shelf": the post's whole text is read (`with_words`), and each web link in it is put.
fn put_on_shelf(st: &mut State, at: At, tx: &mut Tx) {
    with_words(st, at, tx, |st, _, words, tx| {
        let puts: Vec<_> = super::shelf::links(&words)
            .into_iter()
            .map(|(url, title)| crate::client::shelf::Put::Link { url, title })
            .collect();
        if puts.is_empty() {
            attach::notice(st, "No link in this post", tx);
        } else {
            super::shelf::ask_links(st, puts, tx);
        }
    });
}

/// A line of a sheet: pressing it runs `press`.
pub(super) fn sheet_row(
    key: &str,
    label: &str,
    k: &Kit,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(44.0)
        .px(16.0)
        .center_y()
        .role("button")
        .label(label)
        .on_press(press)
        .child(text(label).font(k.ty.ui).color(k.c.text_base))
}

/// The one menu on the iPhone, as iMessage's tapback (app.md, Thread and post controls): the post
/// stays lit while the window around it dims, the reaction pill sits just above it and Rune's
/// menu just under it, with Reply, Forward, Copy text, Select text, Copy link and Share…. A tap
/// outside closes both.
fn lifted(
    st: &State,
    at: At,
    pressed: Option<image::remove::Removing>,
    k: &Kit,
    cx: &Cx<State>,
    layer: &mut Vec<El>,
) {
    let Some([x, y, w, h]) = cx.window_layout(&format!("{}-row", at.key())) else {
        return;
    };
    let (ww, wh) = cx.window_size();
    // The dim, in four pieces around the post, so the post shows lifted out of it.
    let dim = k.c.scrim;
    let piece = |key: &str, l: f32, t: f32, pw: f32, ph: f32| {
        el().key(key)
            .w(pw.max(0.0))
            .h(ph.max(0.0))
            .fill(dim)
            .pin(Some(l), Some(t), None, None)
    };
    layer.push(piece("post-dim-top", 0.0, 0.0, ww, y));
    layer.push(piece("post-dim-foot", 0.0, y + h, ww, wh - y - h));
    layer.push(piece("post-dim-left", 0.0, y, x, h));
    layer.push(piece("post-dim-right", x + w, y, ww - x - w, h));
    // The menu goes under the post; above the pill when the post sits too low for it; else, on a
    // post that leaves room for neither, at the window's foot over the post, and the pill rises
    // to sit just above it so the menu never covers the pill. Its height is last frame's, or its
    // rows' on the frame it opens. The anchor is always a place the menu fits under, so Rune
    // never flips it onto the pill.
    let (menu, rows) = menu_items(
        st,
        at,
        pressed,
        Menu::new("post-menu").standard().padding(MENU_PAD),
    );
    let menu_h = cx
        .window_layout("post-menu-menu")
        .map_or(rows as f32 * PILL_H + 2.0 * MENU_PAD, |r| r[3]);
    let mut pill_top = (y - PILL_GAP - PILL_H).max(PILL_GAP);
    let above = pill_top - PILL_GAP - menu_h;
    let menu_top = if y + h + PILL_GAP + menu_h <= wh - PILL_GAP {
        y + h + PILL_GAP
    } else if above >= PILL_GAP {
        above
    } else {
        let top = (wh - PILL_GAP - menu_h).max(PILL_GAP);
        pill_top = pill_top.min(top - PILL_GAP - PILL_H).max(PILL_GAP);
        top
    };
    menu.open(true)
        .modal(false)
        .at(x + 12.0, menu_top)
        .min_width(220.0)
        .label("Post actions")
        .on_close(close)
        .build_overlay(&k.with_touch_controls(true), layer);
    // Last, so it sits over the menu's dismiss layer and takes its own taps.
    let mut quick = pill("post-menu-reactions".into(), PILL_H, k);
    for (emoji, name) in QUICK {
        quick = quick.child(
            pill_button(
                Button::new(emoji).on_press(move |st: &mut State, tx: &mut Tx| {
                    close(st);
                    react(st, at, emoji.to_owned(), tx)
                }),
                PILL_H,
                k,
            )
            .key(format!("menu-react-{name}"))
            .label(format!("React with {name}")),
        );
    }
    quick = quick.child(
        IconButton::from_el_with(|ink| {
            super::icons::mark(&super::icons::REACT, super::icons::GLYPH, ink)
        })
        .variant(IconButtonVariant::Ghost)
        .side(PILL_H)
        .build(k)
        .radius(PILL_H / 2.0)
        .on_press(move |st: &mut State| open_picker(st, at))
        .key("menu-react-add")
        .label("Add reaction"),
    );
    layer.push(quick.pin(Some(x + 12.0), Some(pill_top), None, None));
}

/// The iPhone menu's items: Quote (with a selection in the post), Reply, Edit, Forward, Copy text,
/// Select text (on a Direct message), Copy link, Put on shelf and Share…, and how many rows that is.
fn menu_items(
    st: &State,
    at: At,
    pressed: Option<image::remove::Removing>,
    m: Menu,
) -> (Menu, usize) {
    let mut rows = 0;
    let mut m = m;
    let mut add = |m: Menu, i: MenuItem| {
        rows += 1;
        m.item(i)
    };
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        m = add(
            m,
            MenuItem::new("Quote")
                .key("menu-quote")
                .on_select_tx(|st: &mut State, tx: &mut Tx| quote_selected(st, tx)),
        );
    }
    if !at.root {
        m = add(
            m,
            MenuItem::new("Reply")
                .key("menu-reply")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        );
    }
    if offers_edit(st, at) {
        m = add(
            m,
            MenuItem::new("Edit")
                .key("menu-edit")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| edit(st, at, tx)),
        );
    }
    if let Some(item) = read_item(st, at) {
        m = add(m, item);
    }
    m = add(
        m,
        MenuItem::new("Forward").key("menu-forward").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                close(st);
                ask_forward(st, at, tx);
            },
        ),
    );
    m = add(
        m,
        MenuItem::new("Copy text")
            .key("menu-copy")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_text(st, at, tx)),
    );
    if at.direct {
        m = add(
            m,
            MenuItem::new("Select text")
                .key("menu-select")
                .on_select(move |st: &mut State| {
                    close(st);
                    st.acts.selecting = Some(at);
                }),
        );
    }
    m = add(
        m,
        MenuItem::new("Copy link")
            .key("menu-link")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_link(st, at, tx)),
    );
    if offers_shelf(st, at) {
        m = add(
            m,
            MenuItem::new("Put on shelf")
                .key("menu-shelf")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| put_on_shelf(st, at, tx)),
        );
    }
    m = add(
        m,
        MenuItem::new("Share…")
            .key("menu-share")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| share(st, at, tx)),
    );
    if let Some(r) = pressed {
        rows += 1;
        m = m.separator().item(image::remove::item(r));
    }
    (m, rows)
}

/// Select text, on the iPhone's Direct message: the message's Markdown as selectable text, with
/// the system's handles and Quote under it in the dialog. Done or a tap outside returns to the
/// conversation.
fn select_view(st: &State, at: At, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some(s) = said(st, at) else { return };
    // Only the text scrolls, so Done and Quote stay on the screen however long the message is.
    let mut body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(12.0)
        .child(
            Button::new("Done")
                .on_press(done_selecting)
                .build(k)
                .key("select-done"),
        )
        .child(
            col()
                .key("select-scroll")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(
                    el().key(format!("select-body-{}", at.post))
                        .w_full()
                        .min_w(0.0)
                        .on_selection_change(selected(at))
                        .child(crate::ui::theme::select_tree(
                            crate::ui::tables::build(
                                Markdown::new(&s.words)
                                    .html_as_text(true)
                                    .wrap_anywhere(true)
                                    .selectable(true),
                                &s.words,
                                crate::ui::code::Doc::new(format!("select-{}", at.post)),
                                k,
                            ),
                            k,
                        )),
                ),
        );
    // Quote sits in the dialog, under the text: the dialog is modal, so the floating Quote
    // would not take a press.
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        body = body.child(
            Button::new("Quote")
                .variant(ButtonVariant::Outline)
                .help("Quote the selection in the reply")
                .on_press(|st: &mut State, tx: &mut Tx| quote_selected(st, tx))
                .build(k)
                .key(format!("quote-{}", at.post))
                .keeps_text_selection(),
        );
    }
    Dialog::new("select-text", "Select text")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(done_selecting)
        .build(k, layer);
    super::dialog_surface::keep_clear(cx, super::dialog_surface::MARGIN, layer);
}

/// Leaves Select text: the selection goes and the conversation shows again.
fn done_selecting(st: &mut State) {
    st.acts.selecting = None;
    st.acts.selected = None;
}

/// Add reaction: every emoji, found by its name.
fn picker(
    st: &State,
    at: Option<At>,
    to: Option<super::attach::Target>,
    k: &Kit,
    layer: &mut Vec<El>,
) {
    let found = super::emoji::find(&st.acts.search.text);
    let mut grid = row().key("emoji-grid").w_full().gap(2.0).flex_wrap();
    for (emoji, name) in found {
        grid = grid.child(
            Button::new(emoji)
                .variant(ButtonVariant::Ghost)
                .help(name)
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    st.acts.picking = None;
                    st.acts.draft_emoji = None;
                    if let Some(at) = at {
                        react(st, at, emoji.to_owned(), tx);
                    } else if let Some(to) = to {
                        super::mac_box::insert_emoji(st, to, emoji, tx);
                    }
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
                .selection_color(crate::ui::theme::selection(k))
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
    Dialog::new(
        "emoji-picker",
        if to.is_some() {
            "Emoji"
        } else {
            "Add reaction"
        },
    )
    .open(true)
    .width(360.0)
    .fit()
    .child(body)
    .on_close(|st: &mut State| {
        st.acts.picking = None;
        st.acts.draft_emoji = None;
    })
    .build(k, layer);
}

/// Opens Forward's picker on the post at `at`.
fn ask_forward(st: &mut State, at: At, tx: &mut Tx) {
    st.acts.forwarding = Some(at);
    destination_picker::reset(st, Some(tx));
}

/// Forward's picker while it is open: the channels and roles; a pick opens a new thread there
/// with the post quoted and a line linking it in the box, unsent.
pub(super) fn destinations(st: &State) -> Option<Picker> {
    let at = st.acts.forwarding?;
    let nav = home::nav_now(st);
    // A row's key names its destination, not its place in the list: the nav is read again while
    // the picker is open, and the marked row is kept by key.
    // A role is found by its display name or its id.
    let choice = |key: String, name: String, sign: Sign, place: Place| Choice {
        key,
        finds: match &place {
            Place::Role(role) => vec![name.clone(), role.clone()],
            _ => vec![name.clone()],
        },
        name,
        sign,
        pick: Rc::new(move |st: &mut State, tx: &mut Tx| forward(st, at, place.clone(), tx)),
    };
    let general = Place::Channel(topics::Channel::General, "General".to_owned());
    let mut channels = vec![choice(
        "forward-general".to_owned(),
        "General".to_owned(),
        Sign::Channel(&super::icons::HASH),
        general,
    )];
    let mut direct = Vec::new();
    if let Some(nav) = nav {
        for w in &nav.works {
            channels.push(choice(
                format!("forward-c-{}", w.slug),
                w.name.clone(),
                Sign::Channel(home::channel_sign()),
                Place::Channel(topics::Channel::Work(w.slug.clone()), w.name.clone()),
            ));
        }
        for role in nav.role_ids() {
            direct.push(choice(
                format!("forward-r-{role}"),
                home::name(role),
                Sign::Role(role.to_owned()),
                Place::Role(role.to_owned()),
            ));
        }
    }
    let mut groups = vec![("Channels", channels)];
    if !direct.is_empty() {
        groups.push(("Direct", direct));
    }
    Some(Picker {
        title: "Forward to",
        key: "forward-picker",
        list: "forward-list",
        field: "Filter destinations",
        groups,
    })
}

fn forward(st: &mut State, at: At, place: Place, tx: &mut Tx) {
    st.acts.forwarding = None;
    with_words(st, at, tx, move |st, s, words, _| {
        let thread = st
            .open_conversations()
            .find_map(|screen| match screen {
                Screen::Thread(t) if t.id == at.thread => match &t.read {
                    super::thread::Read::Ready(r) => Some(r.id),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or(at.thread);
        let line = forwarded(
            &quote(&words),
            &s.forwarded[0],
            &s.forwarded[1],
            &link(&s.origin, thread, at.post),
        );
        if st.width.get() < super::WIDE && matches!(st.top(), Screen::Thread(_)) {
            super::back(st);
        }
        super::channel::open_bare(st, place);
        for (_, s) in st.conversation_screens_mut() {
            if let Screen::Channel(c) = s {
                c.draft.append(&line);
            }
        }
    });
}

/// The most a quote takes of the box, in bytes.
const QUOTE_CAP: usize = 2000;

/// `words` as a Markdown quote: each line after `> `, then an empty line. Over 2,000 bytes it
/// is cut at the last line end that leaves room for `> …`, else at the last whole character.
pub(crate) fn quote(words: &str) -> String {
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

/// What Share… hands the system: the words whole as a quote, then who said them and where. The
/// 2,000 bytes `quote` takes are the reply box's limit, not the share sheet's.
pub(crate) fn share_text(words: &str, name: &str, place: &str) -> String {
    let mut out = String::new();
    for line in words.trim_end_matches('\n').lines() {
        out.push_str(&format!("> {line}\n"));
    }
    format!("{out}\n— {name}, in {place}")
}

/// A post's address in the console.
pub(crate) fn link(origin: &str, thread: u64, post: u64) -> String {
    format!("{origin}/#inbox/topic/{thread}/post/{post}")
}

/// The box Forward fills: the quote, an empty line, and the line that links the original.
pub(crate) fn forwarded(quote: &str, name: &str, place: &str, link: &str) -> String {
    format!("{quote}[Forwarded from {name} in {place}]({link})")
}

#[cfg(test)]
mod tests;
