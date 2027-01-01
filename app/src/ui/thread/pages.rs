//! The page a role's post carries (`yard/docs/design/pages.md`): read once after its thread, then
//! drawn under the message or above a question's buttons, and full screen. A page only shows: a
//! link asks before it opens and "Ask about this" only adds to the reply's draft. Until a page is
//! read or when it cannot be, the post keeps its plain form.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use rune::{Cx, El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit};

use super::{Read, Thread, window};
use crate::client::post_page::{self, NoPage};
use crate::client::thread::Post;
use crate::time::format_local;
use crate::ui::page::{Ask, PageView};
use crate::ui::{Screen, State, home, reading};

/// Read pages kept; one that an open thread shows is kept whatever the count.
const KEPT: usize = 24;

/// The width drawn at until the first layout says the real one.
const FIRST_WIDTH: f32 = 400.0;

/// The space inside a page's border.
const PAD: f32 = 16.0;

struct Held {
    origin: String,
    view: PageView,
    /// The room its parts have in the thread, and its whole height there.
    width: f32,
    height: f32,
}

#[derive(Default)]
pub(in crate::ui) struct Pages {
    held: HashMap<u64, Held>,
    reading: bool,
    /// Pages asked for since a thread was last read, so one that fails waits for the next read.
    tried: HashSet<(String, u64)>,
    /// Pages this app cannot draw.
    unknown: HashSet<(String, u64)>,
    /// The post whose page is over the whole window.
    full: Option<u64>,
}

#[cfg(test)]
impl Pages {
    pub(super) fn holds(&self, post: u64) -> bool {
        self.held.contains_key(&post)
    }
}

thread_local! {
    /// The pages of the frame being drawn, by post: a post's drawing has no state to build with.
    static DRAWN: RefCell<HashMap<u64, El>> = RefCell::default();
}

fn getter<F: for<'a> Fn(&'a State) -> &'a PageView>(f: F) -> F {
    f
}

fn getter_mut<F: for<'a> Fn(&'a mut State) -> &'a mut PageView>(f: F) -> F {
    f
}

fn held_mut(st: &mut State, post: u64) -> &mut PageView {
    let held = st.posted.held.get_mut(&post);
    &mut held.expect("a drawn page is held").view
}

/// The posts with a page in the open threads' windows, newest first.
fn shown(st: &State) -> Vec<(&Thread, &Post)> {
    let mut all: Vec<_> = st
        .conversation_screens()
        .filter_map(|(_, s)| match s {
            Screen::Thread(t) => Some(t),
            _ => None,
        })
        .filter_map(|t| match &t.read {
            Read::Ready(thread) => Some((t, window(t, &thread.posts))),
            _ => None,
        })
        .flat_map(|(t, posts)| posts.iter().filter(|p| p.page).map(move |p| (t, p)))
        .collect();
    all.sort_by_key(|(_, p)| std::cmp::Reverse(p.id));
    all
}

/// A thread was read: closes what a page no longer offered (pages turned off) has over the window,
/// then reads the pages it shows that are not held, one after another.
pub(super) fn landed(st: &mut State) {
    if st
        .posted
        .full
        .is_some_and(|post| offered(st, post).is_none())
    {
        st.posted.full = None;
    }
    let held: Vec<u64> = st.posted.held.keys().copied().collect();
    for post in held {
        if offered(st, post).is_none() {
            held_mut(st, post).dismiss();
        }
    }
    st.posted.tried.clear();
    fetch(st);
}

fn fetch(st: &mut State) {
    if st.posted.reading {
        return;
    }
    let next = shown(st).into_iter().find_map(|(t, p)| {
        let at = (t.origin.clone(), p.id);
        let held = st.posted.held.get(&p.id).is_some_and(|h| h.origin == at.0);
        let skip = held || st.posted.tried.contains(&at) || st.posted.unknown.contains(&at);
        (!skip).then_some(at)
    });
    let Some((origin, post)) = next else {
        return;
    };
    st.posted.tried.insert((origin.clone(), post));
    let from = origin.clone();
    st.posted.reading = reading::run(
        st,
        move |f| post_page::get(f, &from, post),
        move |st, page, _| {
            st.posted.reading = false;
            match page {
                Ok(page) => {
                    let mut view = PageView::new(page);
                    view.set_root(format!("page-{post}"));
                    let held = Held {
                        origin,
                        view,
                        width: FIRST_WIDTH,
                        height: 0.0,
                    };
                    st.posted.held.insert(post, held);
                    trim(st);
                }
                Err(NoPage::Unknown) => {
                    st.posted.unknown.insert((origin, post));
                }
                Err(NoPage::Unread) => {}
            }
            fetch(st);
        },
    );
}

/// Drops the oldest pages past [`KEPT`] that no open thread shows.
fn trim(st: &mut State) {
    let mut over = st.posted.held.len().saturating_sub(KEPT);
    if over == 0 {
        return;
    }
    let open: HashSet<u64> = shown(st).into_iter().map(|(_, p)| p.id).collect();
    let mut ids: Vec<u64> = st.posted.held.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        if over > 0 && !open.contains(&id) {
            st.posted.held.remove(&id);
            over -= 1;
        }
    }
}

/// Post `post` while its page may be over the window: the thread in front has it, with its page
/// still offered.
fn offered(st: &State, post: u64) -> Option<(&Thread, &Post)> {
    let Screen::Thread(t) = st.conversation_top() else {
        return None;
    };
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    let p = thread.posts.iter().find(|p| p.id == post && p.page)?;
    let held = st.posted.held.get(&post)?;
    (held.origin == t.origin).then_some((t, p))
}

/// The post whose page is over the whole window.
fn full(st: &State) -> Option<(&Thread, &Post)> {
    offered(st, st.posted.full?)
}

/// Draws the frame's pages for the posts to take.
pub(in crate::ui) fn show(st: &State, k: &Kit) {
    let mut drawn = HashMap::new();
    let full = full(st).map(|(_, p)| p.id);
    for (t, p) in shown(st) {
        let Some(held) = st.posted.held.get(&p.id).filter(|h| h.origin == t.origin) else {
            continue;
        };
        let el = if full == Some(p.id) {
            // Its controls are in the layer above; the thread keeps its place.
            col().w_full().h(held.height)
        } else {
            block(st, t, p, held, k)
        };
        drawn.insert(p.id, el);
    }
    DRAWN.with(|d| *d.borrow_mut() = drawn);
}

/// Post `p`'s page, when this frame draws it; then the post leaves out its plain form.
pub(in crate::ui) fn take(p: &Post) -> Option<El> {
    DRAWN.with(|d| d.borrow_mut().remove(&p.id))
}

/// The message's words and its page: the words keep the page's plain form when no page is drawn.
pub(super) fn split(p: &Post) -> (&str, Option<El>) {
    let page = take(p);
    let plain = p.page_text.as_deref().filter(|_| page.is_some());
    let words = plain
        .and_then(|plain| p.text.strip_suffix(plain))
        .map_or(p.text.as_str(), str::trim_end);
    (words, page)
}

/// Who posted the page and when its figures were read.
fn source(st: &State, p: &Post, held: &Held, k: &Kit) -> El {
    let at = held.view.page().filled_at.unwrap_or(p.at);
    let line = format!(
        "{} · Figures from {}",
        home::name(&p.sender),
        format_local((st.device.zone)(at))
    );
    text(line)
        .font(k.ty.small)
        .color(k.c.text_weak)
        .wrap()
        .min_w(0.0)
        .grow(1.0)
}

fn parts(st: &State, t: &Thread, post: u64, width: f32, k: &Kit, panels: bool) -> El {
    let thread = t.id;
    let ask: Ask<State> = Rc::new(move |st, tx, part| about(st, tx, thread, post, part));
    PageView::view(
        st,
        getter(move |st: &State| &st.posted.held[&post].view),
        getter_mut(move |st: &mut State| held_mut(st, post)),
        k,
        width,
        st.device.zone,
        Some(&ask),
        true,
        panels,
    )
}

fn block(st: &State, t: &Thread, p: &Post, held: &Held, k: &Kit) -> El {
    let post = p.id;
    let open = Button::new("Full screen")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(move |st: &mut State| st.posted.full = Some(post))
        .build(k)
        .key(format!("page-full-{post}"));
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(source(st, p, held, k))
        .child(open);
    col()
        .key(format!("page-{post}"))
        .w_full()
        .min_w(0.0)
        .padding(PAD)
        .gap(8.0)
        .radius(10.0)
        .border(1.0, k.c.border_weak)
        .on_layout(move |st: &mut State, [_, _, w, h]: [f32; 4]| {
            if let Some(held) = st.posted.held.get_mut(&post) {
                held.width = (w - 2.0 * PAD).max(0.0);
                held.height = h;
            }
        })
        .child(head)
        .child(parts(st, t, post, held.width, k, false))
}

/// "Ask about this": names the part in the reply's draft and puts the cursor there. It never sends.
fn about(st: &mut State, tx: &mut Tx, thread: u64, post: u64, part: &str) {
    st.posted.full = None;
    if !super::edit::blocked(st, thread, tx) {
        let title = &st.posted.held[&post].view.page().title;
        let words = format!("About {part} in “{title}”: ");
        super::add_quote(st, thread, post, &words);
    }
    super::focus_reply(st, tx);
}

/// The page, or one of its diagrams, over the whole window; and the question before a link opens.
pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, top: f32, layer: &mut Vec<El>) {
    let (w, h) = cx.window_size();
    let [_, right, bottom, left] = cx.safe_area();
    if let Some((t, p)) = full(st) {
        layer.push(whole(st, t, p, (w, h), [top, right, bottom, left], k));
    }
    let over = || {
        let held = st.posted.held.iter();
        held.filter(|(id, _)| offered(st, **id).is_some())
    };
    if let Some((&post, _)) = over().find(|(_, h)| h.view.diagram_open()) {
        layer.extend(PageView::full_screen(
            st,
            getter(move |st: &State| &st.posted.held[&post].view),
            getter_mut(move |st: &mut State| held_mut(st, post)),
            k,
            (w, h),
            [top, right, bottom, left],
        ));
    }
    let link = over().find_map(|(id, h)| Some((*id, h.view.link.clone()?)));
    if let Some((post, url)) = link {
        ask_link(post, url, w, k, layer);
    }
}

fn whole(
    st: &State,
    t: &Thread,
    p: &Post,
    (w, h): (f32, f32),
    [top, right, bottom, left]: [f32; 4],
    k: &Kit,
) -> El {
    let close = Button::new("Close")
        .variant(ButtonVariant::Ghost)
        .on_press(|st: &mut State| st.posted.full = None)
        .build(k)
        .key("page-close");
    let width = (w - left - right - 2.0 * PAD).clamp(0.0, 1200.0);
    let head = row()
        .w_full()
        .px(PAD)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(source(st, p, &st.posted.held[&p.id], k))
        .child(close);
    let page = col().w(width).child(parts(st, t, p.id, width, k, true));
    col()
        .key("page-whole")
        .absolute(0.0, 0.0)
        .size(w, h)
        .pt(top)
        .pb(bottom)
        .pl(left)
        .pr(right)
        .fill(k.c.bg_base)
        .modal(false, |st: &mut State| st.posted.full = None)
        .label("Page")
        .child(head)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .key("page-scroll")
                .child(col().w_full().items_center().padding(PAD).child(page)),
        )
}

/// The full address of the link pressed, and Open. Only a web address can be opened.
fn ask_link(post: u64, url: String, w: f32, k: &Kit, layer: &mut Vec<El>) {
    let web = url.starts_with("https://") || url.starts_with("http://");
    let mut body = col().w_full().gap(16.0).px(16.0).pb(16.0).child(
        text(url.clone())
            .font(k.ty.mono)
            .color(k.c.text_base)
            .wrap_anywhere()
            .w_full()
            .key("page-link-address"),
    );
    if web {
        body = body.child(
            row().w_full().justify_end().child(
                Button::new("Open")
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        held_mut(st, post).link = None;
                        crate::platform::open_url(st, tx, &url);
                    })
                    .build(k)
                    .key("page-link-open"),
            ),
        );
    } else {
        body = body.child(
            text("Yard opens only web addresses.")
                .font(k.ty.ui)
                .color(k.c.text_weak)
                .wrap(),
        );
    }
    Dialog::new("page-link", "Open this link?")
        .open(true)
        .width(w.min(480.0) - 32.0)
        .fit()
        .child(body)
        .on_close(move |st: &mut State| held_mut(st, post).link = None)
        .build(k, layer);
}
