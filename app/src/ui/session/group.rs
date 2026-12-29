//! A run page's groups (console-api.md, Sessions, "Group"): the commands between two listed events,
//! folded to one line that counts them, says how many failed and how long they took. Here are which
//! commands make a group, that line, and what a group does when a command joins it or a search hit
//! is in it. A command's own row is `command`'s.

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, Tx, row, text};
use rune_kit::Kit;
use serde_json::Value;

use super::{Session, totals::grouped};
use crate::client::sessions::{Event, Log, Run};
use crate::ui::State;
use crate::ui::system_page::span;

/// What the page lists, in the log's order.
#[derive(Debug)]
pub(super) enum Item<'a> {
    One(&'a Event),
    Commands(Group<'a>),
}

/// Commands with no other listed event between them; one at least.
#[derive(Debug)]
pub(super) struct Group<'a> {
    pub(crate) commands: Vec<&'a Event>,
    /// The listed event after them.
    next: Option<&'a Event>,
}

/// `events` as the page lists them. Usage events, which the totals hold, and the harness
/// reviewer's decisions and calls are left out and end no group.
pub(super) fn items(events: &[Event]) -> Vec<Item<'_>> {
    let mut out: Vec<Item> = Vec::new();
    for e in events {
        let tool = match e.kind.as_str() {
            "usage" | "call1_usage" | "permission" | "reviewer_usage" => continue,
            kind => kind == "tool",
        };
        match out.last_mut() {
            Some(Item::Commands(g)) if tool => {
                g.commands.push(e);
                continue;
            }
            Some(Item::Commands(g)) => g.next = Some(e),
            _ => {}
        }
        out.push(if tool {
            Item::Commands(Group {
                commands: vec![e],
                next: None,
            })
        } else {
            Item::One(e)
        });
    }
    out
}

impl Group<'_> {
    /// The number of its first command, which stays the same as others join.
    fn id(&self) -> i64 {
        self.commands[0].n
    }

    /// Its count, how many failed when any did, and how long it took when that is known.
    fn words(&self, run: &Run, now: i64) -> (String, Option<String>, Option<String>) {
        let failed = self
            .commands
            .iter()
            .filter(|e| e.meta.get("failed").and_then(Value::as_bool) == Some(true));
        let failed = Some(failed.count())
            .filter(|n| *n > 0)
            .map(|n| format!("{} failed", grouped(n as u64)));
        let end = match self.next {
            Some(e) => e.at,
            // A job that ended while its run has no end written has no time to give.
            None => run
                .ended_at
                .or_else(|| run.outcome.is_none().then_some(now)),
        };
        let took = self.commands[0]
            .at
            .zip(end)
            .map(|(from, to)| span(to - from));
        (
            format!("{} commands", grouped(self.commands.len() as u64)),
            failed,
            took,
        )
    }

    /// The line it folds to, and whether it is open; `None` for a lone command, which is its own row.
    pub(super) fn line(&self, s: &Session, run: &Run, now: i64, k: &Kit) -> Option<(El, bool)> {
        if self.commands.len() == 1 {
            return None;
        }
        let (at, id) = (s.at, self.id());
        let open = s.groups.contains(&id);
        let (count, failed, took) = self.words(run, now);
        let label = [Some(&count), failed.as_ref(), took.as_ref()]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        let part = |words: String| text(words).font(k.ty.ui).wrap().min_w(0.0);
        let mut words = row().grow(1.0).min_w(0.0).flex_wrap().gap(8.0);
        words = words.child(part(count).font(k.ty.ui_medium).color(k.c.text_base));
        if let Some(failed) = failed {
            words = words.child(part(failed).color(k.c.danger.fg));
        }
        if let Some(took) = took {
            words = words.child(part(took).color(k.c.text_muted));
        }
        let line = row()
            .key(format!("group-{id}"))
            .w_full()
            .min_h(32.0)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(label.join(", "))
            .expanded(open)
            .focusable(true)
            .on_press(toggle(at, id))
            .child(words)
            .child(super::arrow(open, k));
        Some((line, open))
    }
}

/// Opens or folds group `id`, whose line stays where it is.
fn toggle(at: u64, id: i64) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        let Some(s) = super::find(st, at) else { return };
        if !s.groups.remove(&id) {
            s.groups.insert(id);
        }
        tx.keep_on_screen(format!("group-{id}"));
    }
}

/// The group of several commands that holds event `n`.
pub(super) fn holding(log: &Log, n: i64) -> Option<i64> {
    items(&log.events).into_iter().find_map(|item| match item {
        Item::Commands(g) if g.commands.len() > 1 && g.commands.iter().any(|e| e.n == n) => {
            Some(g.id())
        }
        _ => None,
    })
}

/// The command `log` ends with, when no other is beside it: the next command makes a group of it.
pub(super) fn lone(log: &Log) -> Option<i64> {
    match items(&log.events).pop() {
        Some(Item::Commands(g)) if g.commands.len() == 1 => Some(g.id()),
        _ => None,
    }
}

/// Keeps the row of command `n` where it is while its group's line is put in above it. With the end
/// in view the page follows the end instead, and a row below the view moves nothing in it.
pub(super) fn hold(n: i64, tx: &mut Tx) {
    const VIEW: &str = "session-events";
    // The end is in view, and the view's foot.
    let view = Rc::new(Cell::new((true, 0.0)));
    let (end, foot) = (Rc::clone(&view), Rc::clone(&view));
    tx.read_scroll_offset(VIEW, move |_: &mut State, at, _| {
        end.set((at.is_none_or(|at| at.max[1] - at.offset[1] <= 1.0), 0.0));
    });
    tx.read_layout(VIEW, move |_: &mut State, rect, _| {
        foot.set((foot.get().0, rect.map_or(0.0, |[_, y, _, h]| y + h)));
    });
    let key = format!("event-{n}");
    tx.read_layout(key.clone(), move |_: &mut State, rect, tx| {
        let (at_end, foot) = view.get();
        if !at_end && rect.is_some_and(|[_, y, _, _]| y < foot) {
            tx.keep_on_screen(key);
        }
    });
}

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;
