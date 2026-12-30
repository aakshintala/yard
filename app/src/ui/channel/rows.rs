//! The channel's and the Direct page's list of rows, virtualised: only the rows near the screen
//! are built and laid out, however many are loaded. A row is a day line, a thread's entry or a
//! message; its key in the list is [`key`]'s, which every jump to a row scrolls to.

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, GrowthSpec, col};
use rune_kit::Kit;

use super::entry::{day_line, entry};
use super::{Channel, Place, direct};
use crate::ui::{Device, Screen, State};

/// The height a row not yet laid out is taken to have.
const ESTIMATE: f32 = 80.0;

#[derive(Clone)]
enum Row {
    /// The day line above the thread or message with this id.
    Day(u64, String),
    Thread(u64),
    Message(u64),
}

impl Row {
    fn key(&self) -> String {
        match self {
            Row::Day(id, _) => format!("row-day-{id}"),
            Row::Thread(id) => format!("row-entry-{id}"),
            Row::Message(id) => format!("row-message-{id}"),
        }
    }

    fn id(&self) -> Option<u64> {
        match self {
            Row::Day(..) => None,
            Row::Thread(id) | Row::Message(id) => Some(*id),
        }
    }
}

/// The ids of the threads and messages of `c`, in the order they are drawn.
pub(super) fn ids(c: &Channel) -> impl Iterator<Item = u64> {
    direct::merged(&c.rows, &c.messages)
        .into_iter()
        .map(|item| match item {
            direct::Item::Thread(r) => r.id,
            direct::Item::Message(p) => p.id,
        })
}

/// The key of the list's row for thread or message `id`, built or not; `None` when it is not
/// loaded.
pub(super) fn key(c: &Channel, id: u64) -> Option<String> {
    if c.rows.iter().any(|r| r.id == id) {
        Some(Row::Thread(id).key())
    } else {
        c.messages
            .iter()
            .any(|p| p.id == id)
            .then(|| Row::Message(id).key())
    }
}

/// The loaded rows of `c` as one virtualised stack. `day` names the day of a time.
pub(super) fn stack(c: &Channel, day: fn(i64) -> String, k: &Kit, device: &Device) -> El {
    let mut rows = Vec::new();
    let mut last = None;
    for item in direct::merged(&c.rows, &c.messages) {
        let (id, row) = match &item {
            direct::Item::Thread(r) => (r.id, Row::Thread(r.id)),
            direct::Item::Message(p) => (p.id, Row::Message(p.id)),
        };
        let d = day(item.at());
        if last.as_ref() != Some(&d) {
            rows.push(Row::Day(id, d.clone()));
            last = Some(d);
        }
        rows.push(row);
    }
    let rows: Rc<[Row]> = rows.into();
    let (keys, seen) = (Rc::clone(&rows), Rc::clone(&rows));
    // The builders run after the view, so they find this page again by what only it holds.
    let (of, shown) = (Rc::clone(&c.reach), Rc::clone(&c.reach));
    let (k, device) = (k.clone(), device.clone());
    col()
        .key("channel-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows_key_with(
            rows.len(),
            ESTIMATE,
            move |_: &State, i, emit: &mut dyn FnMut(&str)| emit(&keys[i].key()),
            move |st: &State, i| {
                let built = page(st, &of).and_then(|c| built(c, &rows[i], &k, &device));
                // The wrapper takes the list's key; the row keeps its own inside it.
                col().w_full().children(built)
            },
        )
        .on_visible_rows(move |st: &mut State, range| {
            let near = seen
                .get(range)
                .map(|r| r.iter().filter_map(Row::id).collect())
                .unwrap_or_default();
            let Some(c) = st.conversation_screens_mut().find_map(|(_, s)| match s {
                Screen::Channel(c) if Rc::ptr_eq(&c.reach, &shown) => Some(c),
                _ => None,
            }) else {
                return false;
            };
            c.near = near;
            direct::check(st);
            false
        })
}

fn page<'a>(st: &'a State, of: &Rc<Cell<Option<[f32; 2]>>>) -> Option<&'a Channel> {
    st.conversation_screens().find_map(|(_, s)| match s {
        Screen::Channel(c) if Rc::ptr_eq(&c.reach, of) => Some(c),
        _ => None,
    })
}

fn built(c: &Channel, row: &Row, k: &Kit, device: &Device) -> Option<El> {
    Some(match row {
        Row::Day(_, words) => day_line(words.clone(), k),
        Row::Thread(id) => {
            let r = c.rows.iter().find(|r| r.id == *id)?;
            let thumbs = matches!(c.place, Place::Channel(..));
            entry(
                r,
                c.whole.get(&r.id),
                &c.origin,
                c.nav.as_ref(),
                k,
                device.phone,
                thumbs,
                &c.ticks,
                match &c.place {
                    Place::Role(role) => Some(role.as_str()),
                    _ => None,
                },
                (device.now)(),
            )
        }
        Row::Message(id) => {
            let p = c.messages.iter().find(|p| p.id == *id)?;
            let newest = c.messages.last().is_some_and(|n| n.id == p.id);
            let fold = c.threads.iter().find(|t| t.root == p.id);
            // Messages are read only from a standing topic, so it is set.
            let standing = c.standing.unwrap_or_default();
            direct::message(
                p,
                fold,
                standing,
                newest,
                c,
                k,
                device.phone,
                (device.now)(),
            )
        }
    })
}
