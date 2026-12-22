//! The one picker that "Forward to", "Put on shelf" and "Which link?" draw (console-api.md,
//! The destination picker): its groups, filter, keys and focus. What each row does, and when a
//! picker is open, are its callers'.

use std::rc::Rc;

use rune::{Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, text};
use rune_kit::{Dialog, Kit, TextField, search::Fold};

use super::{Fit, State, home, mark};

/// The key of the filter field.
const FIELD: &str = "destination-filter";
/// The space the panel leaves to the window's edges.
const MARGIN: f32 = 16.0;
/// The most height the list takes; past it, it scrolls.
const LIST_MAX: f32 = 360.0;
/// The space between the list's lines.
const GAP: f32 = 2.0;

/// What has been typed and marked in the open picker; reset each time one opens.
#[derive(Default)]
pub(super) struct Typed {
    filter: TextEdit,
    /// The key of the row Up and Down marked.
    marked: Option<String>,
}

/// An open picker.
pub(super) struct Picker {
    pub title: &'static str,
    /// The dialog's key, and the list's.
    pub key: &'static str,
    pub list: &'static str,
    /// The filter field's accessible name.
    pub field: &'static str,
    /// The groups under their headings; with one group, none is drawn.
    pub groups: Vec<(&'static str, Vec<Choice>)>,
}

/// One row.
pub(super) struct Choice {
    pub key: String,
    pub name: String,
    /// What the filter matches: any one of these.
    pub finds: Vec<String>,
    pub sign: Sign,
    pub pick: Pick,
}

/// What pressing a row, or Return on it, does.
pub(super) type Pick = Rc<dyn Fn(&mut State, &mut Tx)>;

/// What stands before a row's name, as in the left column.
pub(super) enum Sign {
    None,
    Channel(&'static str),
    Role(String),
}

/// A picker is opening, or moving to its next step: nothing is typed or marked, and the field
/// takes the focus, except on the iPhone, where its keyboard would cover the list.
pub(super) fn reset(st: &mut State, tx: Option<&mut Tx>) {
    st.destination = Typed::default();
    st.destination.filter.focused = !st.device.phone;
    if let (false, Some(tx)) = (st.device.phone, tx) {
        tx.focus_when_shown(FIELD, false);
    }
}

fn picker(st: &State) -> Option<Picker> {
    super::post_actions::destinations(st).or_else(|| super::shelf::destinations(st))
}

fn close(st: &mut State) {
    st.acts.forwarding = None;
    super::shelf::close_picker(st);
}

/// The rows of `p` the filter leaves, group by group.
fn shown<'a>(p: &'a Picker, typed: &str) -> Vec<(&'static str, Vec<&'a Choice>)> {
    let typed = typed.trim();
    let query = typed.strip_prefix('#').unwrap_or(typed);
    let fold = Fold::default();
    let found =
        |c: &Choice| query.is_empty() || c.finds.iter().any(|f| !fold.find(f, query).is_empty());
    p.groups
        .iter()
        .map(|(heading, rows)| (*heading, rows.iter().filter(|c| found(c)).collect()))
        .collect()
}

/// Whether a picker is open, and so has the keys.
pub(super) fn is_open(st: &State) -> bool {
    st.acts.forwarding.is_some() || super::shelf::picking(st)
}

/// Up and Down move the marked row, Return picks it (the first when none is marked) and Escape
/// closes. Returns whether the key was taken; Return on a focused row or button is its own.
pub(super) fn key(st: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl {
        return false;
    }
    match ev.key {
        Key::Escape => {
            close(st);
            true
        }
        // Focus moves to a control of its own, which Return then presses.
        Key::Tab => {
            st.destination.marked = None;
            false
        }
        Key::Up | Key::Down | Key::Enter if !ev.mods.shift => {
            let Some(p) = picker(st) else { return false };
            let rows: Vec<&Choice> = shown(&p, &st.destination.filter.text)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .collect();
            let at = st
                .destination
                .marked
                .as_ref()
                .and_then(|m| rows.iter().position(|c| c.key == *m));
            let to = match (&ev.key, at) {
                (Key::Enter, None) if !st.destination.filter.focused => return false,
                (Key::Enter, _) => {
                    if let Some(c) = rows.get(at.unwrap_or(0)) {
                        (c.pick)(st, tx);
                    }
                    return true;
                }
                (Key::Down, None) => Some(0),
                (Key::Down, Some(i)) => Some(i + 1),
                (_, i) => i.and_then(|i| i.checked_sub(1)),
            };
            let marked = to
                .and_then(|i| rows.get(i.min(rows.len().saturating_sub(1))))
                .map(|c| c.key.clone());
            if let Some(key) = &marked {
                tx.scroll_into_view(key.clone());
            }
            st.destination.marked = marked;
            true
        }
        _ => false,
    }
}

/// The open picker, above the keyboard when one is up.
pub(super) fn layer(st: &State, k: &Kit, cx: &mut Cx<State>, layer: &mut Vec<El>) {
    let Some(p) = picker(st) else { return };
    let narrow = st.width.get() < super::WIDE;
    let row_h = k.text_size(38.0).max(if narrow { 44.0 } else { 0.0 });
    let heading_h = k.text_size(36.0);
    let headed = p.groups.len() > 1;
    // The list keeps the height it has unfiltered, so the panel does not jump.
    let lines = p.groups.iter().map(|(_, rows)| rows.len()).sum::<usize>();
    let headings = if headed { p.groups.len() } else { 0 };
    let height = (lines as f32 * row_h
        + headings as f32 * heading_h
        + (lines + headings).saturating_sub(1) as f32 * GAP)
        .min(LIST_MAX);

    let mut list = col().key(p.list).w_full().gap(GAP);
    let mut any = false;
    let nav = home::nav_now(st);
    for (heading, rows) in shown(&p, &st.destination.filter.text) {
        if rows.is_empty() {
            continue;
        }
        any = true;
        if headed {
            list = list.child(col().w_full().h(heading_h).child(home::heading(heading, k)));
        }
        for c in rows {
            let pick = c.pick.clone();
            let mut line = home::list_row(c.key.clone(), c.name.clone())
                .on_press(move |st: &mut State, tx: &mut Tx| pick(st, tx))
                .h(row_h)
                .radius(k.radius.sm)
                .focusable(true)
                // Inside the row: the list scrolls, and would cut a ring outside it.
                .focus_ring(2.0, -2.0, k.c.border_focus);
            if st.destination.marked.as_deref() == Some(c.key.as_str()) {
                line = line.fill(k.c.pressed).a11y_selected(true);
            }
            line = match &c.sign {
                Sign::None => line,
                Sign::Channel(sign) => line.child(
                    text((*sign).to_owned())
                        .font(k.ty.ui)
                        .color(k.c.text_faint)
                        .w(k.text_size(22.0))
                        .a11y_hidden(),
                ),
                Sign::Role(role) => line.child(mark::view(
                    nav.and_then(|n| n.mark(role)),
                    nav.and_then(|n| n.picture(role)),
                    role,
                    22.0,
                    nav.is_some_and(|n| n.direct.iter().any(|d| d.role == *role && d.reading)),
                    k,
                )),
            };
            let name = text(c.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .fit(k);
            list = list.child(k.interactive(line.child(name)));
        }
    }
    if !any {
        list = list.child(
            text("Nothing matches")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .px(16.0)
                .py(8.0),
        );
    }

    let field = TextField::new(p.field, &st.destination.filter)
        .hide_label()
        .placeholder("Filter")
        .selection_color(crate::ui::theme::selection(k))
        .on_edit(|st: &mut State| &mut st.destination.filter)
        .build(k)
        .key(FIELD);
    let body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .pb(8.0)
        .child(el().w_full().h(1.0).fill(k.c.border_base))
        .child(col().w_full().px(16.0).py(8.0).child(field))
        .child(
            col()
                .child(list)
                .scroll(ScrollSpec::default())
                .w_full()
                .h(height)
                .shrink()
                .min_h(0.0),
        );
    Dialog::new(p.key, p.title)
        .open(true)
        .width(320.0)
        .fit()
        .layer_margin(MARGIN)
        .child(body)
        .on_close(close)
        .build(k, layer);
    // The dialog centres in the whole window; keep it clear of the status bar and the keyboard.
    let [top, _, bottom, _] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    if let Some(boxed) = layer.pop() {
        layer.push(boxed.pt(MARGIN + top).pb(MARGIN + bottom));
    }
}

#[cfg(test)]
mod tests;
