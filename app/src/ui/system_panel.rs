//! The System panel (console-api.md, "The System panel"): the "System at a glance" glyph beside
//! the Settings gear and what it opens over whatever is on screen, a popover from 900 points and
//! a sheet under it. It holds its own read of `GET /api/system` in the state, so opening it
//! changes no place. Its Needs attention rows are the System page's (`system_page.rs`).

use rune::{Cx, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Placement, Popover, Sheet, SheetDetent, SheetState};

use super::system_fuel::{Runway, figure_ink, rate_words, runway};
use super::system_page::{
    self, DAY, Mark, Opens, attention, attention_row, counted, day_part, mark,
};
use super::system_tabs::Tab;
use super::{State, WIDE, icons, nav, system, ticket};
use crate::client::system::{self as client, Host, Quota};

/// How wide the popover is, and the most of the window's height it takes before it scrolls.
const WIDTH: f32 = 360.0;
const TALLEST: f32 = 0.72;

/// The glyph's key at the left column's foot, and at the top right of Home under 900 points.
pub(super) const SIDE: &str = "side-glance";
pub(super) const HOME: &str = "home-glance";
/// What holds the panel's contents. Opening puts focus here, so Tab goes on into the panel.
const PANEL: &str = "glance-panel";

/// The panel: whether it is open, and its own read.
#[derive(Default)]
pub(super) struct Open {
    /// Shown, in whichever of the two shapes the window's width gives it.
    shown: bool,
    sheet: SheetState,
    read: Read,
    /// The last read asked for: an answer to an earlier one is dropped.
    seq: u64,
}

impl Open {
    pub(super) fn shown(&self) -> bool {
        self.shown
    }

    /// Whether the read for this opening has answered or failed.
    #[cfg(test)]
    pub(super) fn landed(&self) -> bool {
        self.shown && !matches!(self.read, Read::Loading)
    }
}

#[derive(Default)]
enum Read {
    #[default]
    Loading,
    Ready(Box<client::System>),
    Failed,
}

/// The glyph beside the Settings gear, keyed `key`: it opens the panel, or closes it.
pub(super) fn control(open: bool, key: &'static str, k: &Kit) -> El {
    let glyph = icons::glyph_sized(&icons::GLANCE, "System at a glance", icons::GEAR_SIZE)
        .expanded(open)
        .on_press(toggle)
        .build(k)
        .key(key);
    Popover::new("system-glance")
        .trigger(glyph)
        .open(open)
        .build_trigger(k)
}

fn toggle(st: &mut State, tx: &mut Tx) {
    if st.system_panel.shown {
        dismiss(st, tx);
        return;
    }
    st.system_panel.shown = true;
    drop(st.system_panel.sheet.open_at(SheetDetent::Large));
    refresh(st);
    tx.focus_when_shown(PANEL, false);
}

/// Closes the panel with nothing opened from it: focus goes back to the glyph.
fn dismiss(st: &mut State, tx: &mut Tx) {
    close(st);
    let glyph = if st.width.get() >= WIDE { SIDE } else { HOME };
    tx.focus(glyph, tx.by_keys());
}

fn close(st: &mut State) {
    let panel = &mut st.system_panel;
    panel.shown = false;
    if panel.sheet.is_open() {
        drop(panel.sheet.close());
    }
    // An answer still on its way is for a panel no longer open.
    panel.seq += 1;
    panel.read = Read::Loading;
}

/// Escape closes the popover. The sheet answers its own.
pub(super) fn escape(st: &mut State) -> bool {
    if !st.system_panel.shown || st.width.get() < WIDE {
        return false;
    }
    close(st);
    true
}

/// Reads System for the panel, which draws no earlier figures meanwhile.
fn refresh(st: &mut State) {
    st.system_panel.read = Read::Loading;
    st.system_panel.seq += 1;
    let seq = st.system_panel.seq;
    let Some(origin) = st.kept() else {
        landed(st, seq, None);
        return;
    };
    let work = move |fetch: &dyn crate::client::Fetch| client::get(fetch, &origin).ok();
    if !super::run(st, work, move |st, answer, _| landed(st, seq, answer)) {
        landed(st, seq, None);
    }
}

/// Read `seq` came back, or `None` for none.
fn landed(st: &mut State, seq: u64, answer: Option<client::System>) {
    let panel = &mut st.system_panel;
    if panel.seq != seq {
        return;
    }
    panel.read = match answer {
        Some(sys) => Read::Ready(Box::new(sys)),
        None => Read::Failed,
    };
}

/// Closes the panel and opens the System page.
fn full_page(st: &mut State, tx: &mut Tx) {
    close(st);
    system::open(st);
    let focus = if st.width.get() >= WIDE {
        st.system_kept.tab.key()
    } else {
        // The page takes focus as it slides in, before its tabs are read.
        "back"
    };
    nav::focus_opened(st, tx, focus, true);
}

/// Closes the panel and opens what a Needs attention row is about, with focus on it.
fn go(st: &mut State, tx: &mut Tx, to: &Opens) {
    close(st);
    let wide = st.width.get() >= WIDE;
    let focus = match to {
        Opens::Nothing => return,
        Opens::Section(section) => {
            system::open(st);
            if let Some(s) = system::find(st) {
                s.to_section = Some(section);
            }
            if wide {
                Tab::holding(section).key()
            } else {
                "back"
            }
        }
        Opens::Ticket(_) => {
            system_page::opener(to.clone())(st);
            if wide { ticket::open_tab(st) } else { "back" }
        }
        Opens::Thread(..) => {
            system_page::opener(to.clone())(st);
            if wide { "thread-close" } else { "back" }
        }
    };
    nav::focus_opened(st, tx, focus, true);
}

/// `ms` until a reset as its largest whole unit: the count, then the unit short and in words.
/// `None` once it has passed.
fn until(ms: i64) -> Option<(i64, &'static str, &'static str)> {
    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;
    match ms {
        ..=0 => None,
        DAY.. => Some((ms / DAY, "d", "day")),
        HOUR.. => Some((ms / HOUR, "h", "hour")),
        _ => Some(((ms / MINUTE).max(1), "m", "minute")),
    }
}

fn heading(words: impl rune::IntoTextStr, k: &Kit) -> El {
    text(words)
        .font(k.ty.body_medium)
        .color(k.c.text_base)
        .wrap()
        .role("heading")
}

/// One limit: its name, what is left and the time to its reset, and under them when it runs out
/// if that comes first. A screen reader hears `said`, not the parts.
fn limit(n: usize, q: &Quota, now: i64, k: &Kit) -> El {
    let name = q.names().map_or(q.name.as_str(), |(_, limit)| limit);
    let resets = q.resets_at.and_then(|at| until(at - now));
    let out = match runway(q, now) {
        Runway::RunsOut { at, .. } => Some(format!("runs out {}", day_part(at))),
        _ => None,
    };
    let mut said = format!("{}, {} percent left", q.full_name(), q.left);
    if let Some((n, _, unit)) = resets {
        let s = if n == 1 { "" } else { "s" };
        said += &format!(", resets in {n} {unit}{s}");
    }
    if let Some(rate) = q.rate {
        said += &format!(", {}", rate_words(rate));
    }
    if let Some(out) = &out {
        said += &format!(", {out}");
    }
    let ink = figure_ink(&runway(q, now), q.left, k);
    let figures = row()
        .grow(1.0)
        .justify_end()
        .gap(8.0)
        .child(
            text(format!("{}% left", q.left))
                .font(k.ty.ui_medium)
                .color(ink),
        )
        .child(
            row().min_w(k.text_size(32.0)).justify_end().child(
                text(resets.map_or_else(String::new, |(n, unit, _)| format!("{n}{unit}")))
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            ),
        );
    col()
        .key(format!("panel-limit-{n}"))
        .w_full()
        .role("text")
        .label(said)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .center_y()
                .gap(6.0)
                .a11y_hidden()
                .child(text(name).font(k.ty.ui).color(k.c.text_base).wrap())
                .children(out.is_some().then(|| mark(Mark::Watch, k).shrink_by(0.0)))
                .child(figures),
        )
        .children(q.rate.map(|rate| {
            row()
                .w_full()
                .flex_wrap()
                .a11y_hidden()
                .child(
                    text(rate_words(rate))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                )
                .children(out.map(|out| {
                    text(format!(", {out}"))
                        .font(k.ty.small)
                        .color(k.c.warning.fg)
                        .wrap()
                }))
        }))
}

/// Fuel in the server's order, a heading over each service's limits.
fn fuel(quota: &[Quota], now: i64, k: &Kit) -> El {
    let mut out = col()
        .key("panel-fuel")
        .w_full()
        .border(1.0, k.c.border_muted)
        .radius(10.0)
        .px(12.0)
        .py(12.0)
        .gap(6.0)
        .child(heading("Fuel", k));
    if quota.is_empty() {
        out = out.child(quiet("Not known", k));
    }
    let mut under = None;
    for (n, q) in quota.iter().enumerate() {
        let service = q.names().map(|(service, _)| service);
        if let Some(service) = service.filter(|_| service != under) {
            out = out.child(
                text(service)
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .wrap()
                    .role("heading"),
            );
        }
        under = service;
        out = out.child(
            col()
                .w_full()
                .pl(if service.is_some() { 12.0 } else { 0.0 })
                .child(limit(n, q, now, k)),
        );
    }
    out
}

/// What a machine has in use of one limit, as drawn: "Off" when it is 0 with nothing in use.
fn used(busy: u32, most: u32, k: &Kit) -> El {
    let (words, font, ink) = match (busy, most) {
        (0, 0) => ("Off".to_owned(), k.ty.small, k.c.text_faint),
        _ => (format!("{busy}/{most}"), k.ty.ui, k.c.text_base),
    };
    column(k).child(text(words).font(font).color(ink))
}

/// The same for a screen reader.
fn used_said(busy: u32, most: u32, what: &str) -> String {
    match (busy, most) {
        (0, 0) => format!("{what}s off"),
        _ => format!("{} in use, limit {most}", counted(busy, what)),
    }
}

/// The width "lanes" and "builds" and the figures under them share.
fn column(k: &Kit) -> El {
    row().w(k.text_size(44.0)).justify_end()
}

fn machine(n: usize, h: &Host, k: &Kit) -> El {
    let watch = !h.past.is_empty() || h.serves_none.is_some();
    let (said, state) = if h.connected {
        (
            format!(
                "{}{}, {}, {}",
                h.shown(),
                if watch { ", needs watching" } else { "" },
                used_said(h.lanes_busy, h.lanes, "lane"),
                used_said(h.builds_busy, h.builds, "build")
            ),
            row()
                .gap(8.0)
                .child(used(h.lanes_busy, h.lanes, k))
                .child(used(h.builds_busy, h.builds, k)),
        )
    } else {
        (
            format!("{}, not connected", h.shown()),
            row()
                .gap(5.0)
                .center_y()
                .child(mark(Mark::Bad, k).shrink_by(0.0))
                .child(text("Not connected").font(k.ty.small).color(k.c.danger.fg)),
        )
    };
    col()
        .key(format!("panel-machine-{n}"))
        .w_full()
        .role("text")
        .label(said)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .a11y_hidden()
                .child(
                    text(h.shown().to_owned())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap(),
                )
                .children(
                    h.connected.then(|| {
                        mark(if watch { Mark::Watch } else { Mark::Good }, k).shrink_by(0.0)
                    }),
                )
                .child(row().grow(1.0).justify_end().child(state)),
        )
}

fn machines(hosts: &[Host], k: &Kit) -> El {
    let named = |what: &str| {
        column(k).child(
            text(what)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .a11y_hidden(),
        )
    };
    let head = row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .child(heading("Machines", k));
    let out = col()
        .key("panel-machines")
        .w_full()
        .border(1.0, k.c.border_muted)
        .radius(10.0)
        .px(12.0)
        .py(12.0)
        .gap(6.0);
    if hosts.is_empty() {
        return out.child(head).child(quiet("No machines.", k));
    }
    out.child(
        head.child(
            row()
                .grow(1.0)
                .justify_end()
                .gap(8.0)
                .child(named("Lanes"))
                .child(named("Builds")),
        ),
    )
    .children(hosts.iter().enumerate().map(|(n, h)| machine(n, h, k)))
}

fn quiet(words: &'static str, k: &Kit) -> El {
    text(words).font(k.ty.ui).color(k.c.text_muted).wrap()
}

/// The Needs attention rows, or nothing when there are none.
fn needs(sys: &client::System, now: i64, k: &Kit) -> Option<El> {
    let rows = attention(sys, now);
    if rows.is_empty() {
        return None;
    }
    let mut out = col()
        .key("panel-attention")
        .w_full()
        .child(heading("Needs attention", k));
    for (n, r) in rows.into_iter().enumerate() {
        let key = format!("panel-attention-{n}");
        let (says, line, opens) = (r.says.clone(), r.line.clone(), r.opens.clone());
        let drawn = attention_row(r, k).px(0.0);
        out = out.child(match opens {
            Opens::Nothing if line.is_empty() => el()
                .key(key)
                .w_full()
                .role("text")
                .label(says)
                .child(drawn.a11y_hidden()),
            Opens::Nothing => el()
                .key(key)
                .w_full()
                .role("text")
                .label(format!("{says}. {line}"))
                .child(drawn.a11y_hidden()),
            to => drawn
                .key(key)
                .role("button")
                .label(says)
                .focusable(true)
                .on_press(move |st: &mut State, tx: &mut Tx| go(st, tx, &to)),
        });
    }
    Some(out)
}

fn body(read: &Read, now: i64, k: &Kit) -> El {
    let mut head = row().w_full().flex_wrap().center_y().gap(8.0).child(
        text("System")
            .font(super::theme::page_heading(k))
            .color(k.c.text_base)
            .role("heading"),
    );
    if let Read::Ready(sys) = read {
        let (word, ink) = match system_page::word(sys, false) {
            "paused" => ("Paused", k.c.warning.fg),
            "stalled" => ("Stalled", k.c.danger.fg),
            _ => ("Running", k.c.success.fg),
        };
        head = head.child(text(word).font(k.ty.ui).color(ink).key("panel-word"));
    }
    let out = col().key("panel-body").w_full().gap(16.0).child(head);
    let out = match read {
        Read::Loading => out.child(quiet("Loading", k).key("panel-loading")),
        Read::Failed => out
            .child(quiet("Could not read System", k).key("panel-failed"))
            .child(
                row().child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Outline)
                        .on_press(|st: &mut State, tx: &mut Tx| {
                            refresh(st);
                            // Retry goes with the words it stood under.
                            tx.focus(PANEL, false);
                        })
                        .build(k)
                        .key("panel-retry"),
                ),
            ),
        Read::Ready(sys) => out
            .children(needs(sys, now, k))
            .child(fuel(&sys.quota, now, k))
            .child(machines(&sys.hosts, k)),
    };
    out.child(
        row().child(
            super::wrapping("Open full page".into(), k, |b| {
                b.variant(ButtonVariant::Outline).on_press(full_page)
            })
            .key("panel-full"),
        ),
    )
}

/// The open panel, over the window.
pub(super) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let panel = &st.system_panel;
    let now = (st.device.now)();
    if st.width.get() >= WIDE {
        if !panel.shown {
            return;
        }
        let tallest = cx.window_size().1 * TALLEST;
        Popover::new("system-glance")
            .label("System at a glance")
            .placement(Placement::TopStart)
            .focus_return_key(SIDE)
            .width(WIDTH)
            .open(true)
            .on_close_tx(dismiss)
            .child(
                col()
                    .key(PANEL)
                    .w_full()
                    .role("group")
                    .label("System")
                    .focusable(true)
                    .max_h(tallest)
                    .scroll(ScrollSpec::default())
                    .child(body(&panel.read, now, k)),
            )
            .build_overlay(k, layer);
        return;
    }
    Sheet::new("system-glance", &panel.sheet)
        .label("System at a glance")
        .focus_return(HOME)
        .bind(|st: &mut State| &mut st.system_panel.sheet)
        .on_close_tx(dismiss)
        .child(
            col()
                .key(PANEL)
                .w_full()
                .role("group")
                .label("System")
                .focusable(true)
                .px(16.0)
                .pb(16.0)
                .child(body(&panel.read, now, k)),
        )
        .build(k, cx, layer);
}
