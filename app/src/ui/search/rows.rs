//! Search result rows, matching and keyboard navigation.

use super::*;
use crate::ui;

/// The key a result's row has.
pub(super) fn row_key(f: &Found) -> String {
    match f {
        Found::Topic(t) => format!("result-{}", t.id),
        Found::Ticket(t) => format!("result-{}", t.id),
        Found::Session(h) => ui::session::hit_key(h),
    }
}

/// Up, Down and Return on the panel (Amendment (11), Keys): Down goes from the field to the
/// first row and on, Up back to the field, Return opens the row. The channels and roles come
/// before the results. Going to the last result reads the next page. Returns whether the key was
/// taken; with a picker open or the panel not drawn, or Return with the field's own, it is not.
pub(in crate::ui) fn key(st: &mut State, key: &Key, tx: &mut Tx) -> bool {
    let Some(s) = drawn(st) else {
        return false;
    };
    // Beside a thread in the rail the keys are the panel's only while its field has the focus,
    // so that the thread's own box keeps its arrow keys.
    if matches!(st.top(), Screen::Thread(_) | Screen::Sheet(_)) && !s.edit.focused {
        return false;
    }
    if s.picker.is_some() {
        return false;
    }
    let rows = s.rows();
    let Some(last) = rows.len().checked_sub(1) else {
        return false;
    };
    let sel = s.sel.filter(|i| *i <= last);
    let to = match (key, sel) {
        (Key::Down, None) => Some(0),
        (Key::Down, Some(i)) => Some((i + 1).min(last)),
        (Key::Up, Some(0)) => None,
        (Key::Up, Some(i)) => Some(i - 1),
        (Key::Enter, Some(i)) => {
            open_row(st, i);
            return true;
        }
        _ => return false,
    };
    let Some(s) = find(st) else {
        return false;
    };
    s.sel = to;
    let at_last_result = to == Some(last) && s.lists_results() && !s.results.is_empty();
    if let Some(i) = to {
        tx.scroll_into_view(rows[i].clone());
        if at_last_result {
            more(st);
        }
    }
    true
}

/// Return on row `i`.
pub(super) fn open_row(st: &mut State, i: usize) {
    let Some(s) = find(st) else {
        return;
    };
    let (places, more) = s.group();
    let group = places.len() + usize::from(more.is_some());
    if let Some(place) = places.get(i).map(|n| n.place.clone()) {
        named::open(st, place);
    } else if i < group {
        named::show_all(st);
    } else if let Some(f) = s.results.get(i - group).cloned() {
        let typed = s.asked.words.clone();
        open_result(st, &f, &typed);
    }
}

/// The byte ranges of `words` in `line`, in order, without overlaps.
pub(in crate::ui) fn matched(line: &str, words: &[&str]) -> Vec<std::ops::Range<usize>> {
    let fold = Fold::default();
    let mut found: Vec<_> = words.iter().flat_map(|w| fold.find(line, w)).collect();
    found.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for r in found {
        match out.last() {
            Some(last) if r.start < last.end => {}
            _ => out.push(r),
        }
    }
    out
}

/// `line` drawn with `words` bold.
pub(super) fn bold(line: String, words: &[&str], k: &Kit) -> El {
    let spans: Vec<Span> = matched(&line, words)
        .into_iter()
        .map(|r| Span {
            weight: Some(700.0),
            ..Span::new(r.start, r.end)
        })
        .collect();
    text(line).font(k.ty.ui).color(k.c.text_base).spans(spans)
}

/// `line` cut to [`LINE`] bytes around its first match, with "…" where it was cut.
pub(super) fn cut(line: &str, words: &[&str]) -> String {
    if line.len() <= LINE {
        return line.to_owned();
    }
    let at = matched(line, words).first().map_or(0, |r| r.start);
    let mut start = at.saturating_sub(LINE / 4);
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + LINE).min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(line[start..end].trim());
    if end < line.len() {
        out.push('…');
    }
    out
}

pub(super) fn small(words: String, k: &Kit) -> El {
    text(words).font(k.ty.small).color(k.c.text_muted)
}

/// One result: a thread's title, place, count and best line, or a ticket's id, title, state
/// and body line. A press opens it.
pub(super) fn result(
    f: &Found,
    words: &[&str],
    typed: &str,
    selected: bool,
    k: &Kit,
    now: i64,
) -> El {
    let (key, label, top, under, line): (String, String, El, String, Option<String>) = match f {
        Found::Topic(t) => {
            // A role's Direct conversation is titled with its id (console-api.md, Search).
            let title = match t.place.kind == "direct" {
                true => display_names::shown(&t.title).unwrap_or_else(|| t.title.clone()),
                false => t.title.clone(),
            };
            let mut place = display_names::place(&t.place.name);
            if t.state == "closed" {
                place += " · Done";
            }
            if t.place.hidden {
                place += " · Hidden";
            }
            if t.matches > 1 {
                place += &format!(" · {} matches", t.matches);
            }
            let line = ui::conversation::row_activity(&t.activity, &t.role_machines, now)
                .unwrap_or_else(|| {
                    let said = links::mentions_to_names(&t.line.text, &display_names::all());
                    format!("{}: {said}", home::name(&t.line.sender))
                });
            (
                row_key(f),
                title.clone(),
                bold(title.clone(), words, k),
                place,
                Some(cut(&line, words)),
            )
        }
        Found::Ticket(t) => {
            let title = format!("{} {}", t.id, t.title);
            let line = t
                .line
                .as_ref()
                .filter(|_| !t.in_title)
                .map(|l| cut(l, words));
            (
                row_key(f),
                title.clone(),
                bold(title, words, k),
                format!("Ticket · {}", t.state),
                line,
            )
        }
        Found::Session(h) => return ui::session::hit(h, words, selected, k, now),
    };
    let at = match f {
        Found::Topic(t) => t.last_at,
        Found::Ticket(t) => t.last_at,
        Found::Session(h) => h.at,
    };
    let open = {
        let f = f.clone();
        let typed = typed.to_owned();
        move |st: &mut State| open_result(st, &f, &typed)
    };
    let mut out = col()
        .key(key)
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(2.0)
        .role("button")
        .label(label)
        .focusable(true)
        .on_press(open)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(top.grow(1.0).min_w(0.0).fit(k))
                .child(small(crate::time::row(at, now, ui::local), k)),
        )
        .child(small(under, k).wrap());
    if let Some(line) = line {
        out = out.child(bold(line, words, k).color(k.c.text_muted).wrap());
    }
    if selected {
        out = out.fill(k.c.bg_deep);
    }
    out
}

/// Opens a result: a thread at its first match, in the rail from 900 points; a ticket as the
/// stub its page stands in for until ticket 23 (app.md) builds the ticket screen, which a search
/// result opens.
pub(super) fn open_result(st: &mut State, f: &Found, typed: &str) {
    let Some(origin) = find(st).map(|s| s.origin.clone()) else {
        return;
    };
    match f {
        Found::Topic(t) => ui::places::route(st, t.id, |st| {
            thread::open_found(st, origin, t.id, t.title.clone(), typed);
        }),
        Found::Ticket(t) => ui::ticket::open(st, t.id.clone()),
        Found::Session(h) => ui::session::open(st, h.run, Some(h.n)),
    }
}
