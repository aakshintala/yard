//! Pages: the live pages roles keep, as a list and one page at a time (pages.md, "Pages in the
//! app"). `yardd` fills a page only when it is read, so the open page is read again while it is
//! on screen and not at all once it is not. What is read, and what the reader has done to the open page,
//! is in `State` ([`Kept`]), since a page's controls change it.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Callout, Kit};

use super::page::PageView;
use super::{Device, Screen, State, card, home, icons, nav};
use crate::client::ReadError;
use crate::client::page::Page;
use crate::client::pages::{self, List, Live};
use crate::time::ago;

/// Seconds between reads of the list, and of a page nothing fills.
const EVERY: f64 = 60.0;
/// Seconds until the read that takes the figures of a fill that was running.
const FILLING: f64 = 2.0;
/// Seconds until a failed read is tried again.
const RETRY: f64 = 10.0;

/// The place itself; what it shows is [`Kept`].
pub struct Pages;

/// What Pages holds of the console at `origin`.
pub(super) struct Kept {
    origin: String,
    list: Option<List>,
    open: Option<Open>,
    /// The open page as drawn: blank until [`Open::drawn`] says what it shows.
    view: PageView,
    /// The read under way, by number: an earlier one's answer lands nothing.
    reading: Option<u64>,
    reads: u64,
    /// When the next read is due, on the frame clock.
    due: f64,
    error: Option<ReadError>,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            origin: String::new(),
            list: None,
            open: None,
            view: PageView::new(Page::default()),
            reading: None,
            reads: 0,
            due: 0.0,
            error: None,
        }
    }
}

/// The page opened from the list.
struct Open {
    name: String,
    /// The last answer; `None` before the first.
    live: Option<Live>,
    /// No page has this name any more.
    gone: bool,
    /// The revision whose figures `view` shows, and when they were read.
    drawn: Option<(u64, Option<i64>)>,
}

fn page(st: &State) -> &PageView {
    &st.live_pages.view
}

fn page_mut(st: &mut State) -> &mut PageView {
    &mut st.live_pages.view
}

/// Pages, on its list.
pub(super) fn open(st: &mut State) {
    close(st);
    again(st);
}

/// Pages as it was left, for Back.
pub(super) fn again(st: &mut State) {
    // Not offered on iPhone until pages are measured there (pages.md).
    if st.device.phone {
        return;
    }
    super::open_place(st, Screen::Pages(Pages));
    read(st);
}

/// Opens the page `name` from the list.
fn choose(st: &mut State, name: String) {
    let kept = &mut st.live_pages;
    kept.open = Some(Open {
        name,
        live: None,
        gone: false,
        drawn: None,
    });
    kept.view = PageView::new(Page::default());
    kept.error = None;
    read(st);
}

fn close(st: &mut State) {
    st.live_pages.open = None;
    st.live_pages.view = PageView::new(Page::default());
    st.live_pages.error = None;
}

/// Whether Pages is what the owner sees: only then is anything read, so only then does `yardd`
/// run a page's queries.
fn on_screen(st: &State) -> bool {
    !st.hidden
        && !st.closed
        && matches!(super::layout::main_screen(st), Screen::Pages(_))
        && !nav::rail_covers(st)
}

pub(super) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !on_screen(st) || off(st) || st.live_pages.reading.is_some() {
        return false;
    }
    let due = st.live_pages.due;
    if now < due {
        tx.wake_at(due);
        return false;
    }
    read(st);
    true
}

/// Reads what is shown now, in place of any read under way. While Pages is off nothing is read:
/// the read is due as soon as it is on again.
fn read(st: &mut State) {
    if off(st) {
        st.live_pages.due = 0.0;
        return;
    }
    let Some(origin) = st.kept() else { return };
    if st.live_pages.origin != origin {
        st.live_pages = Kept {
            origin: origin.clone(),
            reads: st.live_pages.reads,
            ..Kept::default()
        };
    }
    let kept = &mut st.live_pages;
    kept.reads += 1;
    let serial = kept.reads;
    kept.reading = Some(serial);
    let started = match kept.open.as_ref().map(|o| o.name.clone()) {
        None => super::run(
            st,
            move |fetch| pages::list(fetch, &origin),
            move |st, answer, _| {
                if land(st, serial, answer.as_ref().err())
                    && let Ok(list) = answer
                {
                    st.live_pages.list = Some(list);
                }
            },
        ),
        Some(name) => super::run(
            st,
            move |fetch| pages::get(fetch, &origin, &name),
            move |st, answer, _| {
                if land(st, serial, answer.as_ref().err())
                    && let Ok(answer) = answer
                {
                    show(st, answer);
                }
            },
        ),
    };
    if !started {
        land(st, serial, Some(&ReadError::NoAnswer));
    }
}

/// Ends the read `serial` and sets when the next is due; false when another has replaced it.
fn land(st: &mut State, serial: u64, error: Option<&ReadError>) -> bool {
    let now = st.clock;
    let kept = &mut st.live_pages;
    if kept.reading != Some(serial) {
        return false;
    }
    kept.reading = None;
    kept.error = error.copied();
    kept.due = now + if error.is_some() { RETRY } else { EVERY };
    true
}

/// Shows an answer for the open page. New figures of the page as it stands keep what the reader
/// has done to it; a page published again is a new page.
fn show(st: &mut State, answer: Option<Live>) {
    let (clock, now) = (st.clock, (st.device.now)());
    let kept = &mut st.live_pages;
    let Some(open) = &mut kept.open else { return };
    let Some(live) = answer else {
        open.gone = true;
        open.live = None;
        open.drawn = None;
        return;
    };
    open.gone = false;
    kept.due = clock
        + if live.filling {
            FILLING
        } else if live.role_configured {
            (live.refresh_secs as f64).clamp(5.0, EVERY)
        } else {
            EVERY
        };
    if !live.role_configured {
        open.drawn = None;
    } else if let Ok(Some(page)) = &live.page {
        match open.drawn {
            Some((revision, _)) if revision == live.revision => kept.view.update(page.clone()),
            _ => kept.view = PageView::new(page.clone()),
        }
        open.drawn = Some((live.revision, live.filled_at));
        // A part with no earlier figures shows its own failure.
        kept.view
            .set_notes(live.failures.iter().filter_map(|(path, f)| {
                let at = ago(f.figures_at?, now);
                Some((
                    path.clone(),
                    format!("Not refreshed: {}. These figures are from {at}.", f.error),
                ))
            }));
    }
    open.live = Some(live);
}

/// Pages was turned off, perhaps while open: it then reads nothing and shows no figures it still
/// holds.
fn off(st: &State) -> bool {
    home::nav_now(st).is_some_and(|n| !n.pages)
}

/// A diagram of the page, over the window.
pub(super) fn layer(st: &State, k: &Kit, size: (f32, f32), layer: &mut Vec<El>) {
    if on_screen(st) && !off(st) && drawn(st).is_some() {
        layer.extend(PageView::full_screen(st, page, page_mut, k, size));
    }
}

fn drawn(st: &State) -> Option<(u64, Option<i64>)> {
    st.live_pages.open.as_ref()?.drawn
}

fn line(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap()
        .min_w(0.0)
}

fn note(words: impl Into<String>, k: &Kit) -> El {
    col()
        .w_full()
        .px(16.0)
        .pb(8.0)
        .child(Callout::danger().description(words.into()).build(k))
}

pub(super) fn view(st: &State, k: &Kit, back: bool, device: &Device) -> El {
    let kept = &st.live_pages;
    let off = off(st);
    let open = kept.open.as_ref().filter(|_| !off);
    let title = open.map_or("Pages", |o| {
        if o.drawn.is_some() {
            &kept.view.page().title
        } else {
            &o.name
        }
    });
    let mut head = card::bar(device)
        .flex_wrap()
        .children(back.then(|| icons::back(k)))
        .children(open.map(|_| {
            Button::new("All pages")
                .variant(ButtonVariant::Ghost)
                .on_press(|st: &mut State| {
                    close(st);
                    read(st);
                })
                .build(k)
                .key("pages-all")
        }))
        .child(if open.is_some() {
            text(title.to_owned())
                .font(super::theme::page_title(k))
                .color(k.c.text_base)
                .wrap()
                .role("heading")
                .key("pages-title")
        } else {
            card::title(title, device, k).key("pages-title")
        })
        .children(open.and_then(|o| {
            o.live.as_ref().map(|live| {
                let owner = home::name(&live.role);
                let status = match o.drawn {
                    Some((_, Some(at))) => {
                        format!("{owner} · Figures from {}", ago(at, (device.now)()))
                    }
                    _ => owner,
                };
                line(status, k).key("pages-status")
            })
        }))
        .child(el().grow(1.0));
    if !off {
        head = head.child(
            Button::new("Reload")
                .variant(ButtonVariant::Outline)
                .disabled(kept.reading.is_some())
                .on_press(read)
                .build(k)
                .key("pages-reload"),
        );
    }
    let (notes, body, key) = match open {
        _ if off => (
            vec![],
            line("Pages are turned off on this yard.", k),
            "pages-off".into(),
        ),
        None => list(st, k),
        Some(open) => one(st, open, k, device),
    };
    // Keyed by the page, so new figures leave it scrolled where it was.
    let scroll = col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .always_bounce_y(true)
        .child(
            row().w_full().justify_center().child(
                col()
                    .w_full()
                    .max_w(1232.0)
                    .min_w(0.0)
                    .px(16.0)
                    .py(16.0)
                    .child(body),
            ),
        );
    col()
        .key("pages-page")
        .w_full()
        .h_full()
        .child(head)
        .children(card::on(device).then(|| card::rule(device, k)))
        .children(notes)
        .child(card::follow(scroll, device))
}

fn list(st: &State, k: &Kit) -> (Vec<El>, El, String) {
    let kept = &st.live_pages;
    let failed = kept.error.map(|_| note("Could not read the pages.", k));
    let body = match &kept.list {
        None if failed.is_some() => col(),
        None => line("Loading", k),
        Some(l) if !l.on => line("Pages are turned off on this yard.", k),
        Some(l) if l.pages.is_empty() => line("No role has published a page.", k),
        Some(l) => col()
            .w_full()
            .role("list")
            .children(l.pages.iter().map(|p| {
                let name = p.name.clone();
                let owner = if p.role_configured {
                    home::name(&p.role)
                } else {
                    format!("{}, no longer a role: not refreshed", home::name(&p.role))
                };
                home::press_row(
                    format!("pages-open-{name}"),
                    format!("{name}, {owner}"),
                    move |st: &mut State| choose(st, name.clone()),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(p.name.clone())
                                .font(k.ty.body_medium)
                                .color(k.c.text_base)
                                .wrap_anywhere(),
                        )
                        .child(line(owner, k)),
                )
            })),
    };
    (failed.into_iter().collect(), body, "pages-list".into())
}

fn one(st: &State, open: &Open, k: &Kit, device: &Device) -> (Vec<El>, El, String) {
    let kept = &st.live_pages;
    let key = format!("pages-scroll-{}", open.name);
    let mut notes = Vec::new();
    if kept.error.is_some() {
        notes.push(note("Could not read this page.", k));
    }
    let live = open.live.as_ref();
    if let Some(reason) = live.and_then(|l| l.page.as_ref().err().or(l.failure.as_ref())) {
        notes.push(note(format!("Not refreshed: {reason}"), k));
    }
    let body = if open.gone {
        line("No page has this name any more.", k)
    } else if let Some(live) = live.filter(|l| !l.role_configured) {
        line(
            format!(
                "{} is no longer a role here, so this page is not refreshed and shows no figures.",
                home::name(&live.role)
            ),
            k,
        )
    } else if open.drawn.is_some() {
        let width = (device.pane[0] - 32.0).max(0.0);
        PageView::view(st, page, page_mut, k, width, device.zone, None, false)
    } else if kept.error.is_some() || live.is_some_and(|l| !l.filling && l.failure.is_some()) {
        col()
    } else {
        line("Getting the figures", k)
    };
    (notes, body, key)
}

#[cfg(test)]
pub(super) fn settled(st: &State) -> bool {
    st.live_pages.reading.is_none()
}

#[cfg(test)]
mod tests;
