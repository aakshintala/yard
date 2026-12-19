//! A channel's shelf (console-api.md, The channel's shelf): its Pinned, Tickets and "From
//! threads, newest first" sections, each row opening its file, link or ticket, with Pin or Unpin
//! and "Remove from shelf" under the row's ⋯; and "Put on shelf", which asks for a channel, the
//! current one first, and puts a ticket or a post's link there. From 900 points the shelf is a
//! card in the right pane, as a thread is (`rail` in `ui.rs`), and the channel's Shelf glyph
//! shows pressed while it is on top; under 900 it opens from the channel's More as a screen of
//! its own (app.md, The shelf). The writes are session writes (`client::shelf`).

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{ButtonVariant, Dialog, Kit, Menu, MenuItem};

use super::channel::Place;
use super::icons::{self, CLOSE, FILE, LINK, MORE, TICKETS};
use rune::Icon;
use super::settings::note;
use super::{Device, Screen, State, card, home, ticket};
use crate::client::files;
use crate::client::picture::{WriteError, Written};
use crate::client::shelf::{self as client, Item, Put};
use crate::client::topics::Channel;
use crate::ui::Fit as _;

pub struct Shelf {
    pub(super) channel: Channel,
    /// The channel's name, under the title in a card.
    name: String,
    origin: String,
    read: Read,
}

enum Read {
    Loading,
    Ready(client::Shelf),
    Failed,
}

/// The shelf's menus: the item whose ⋯ is open, and the channel picker of "Put on shelf".
#[derive(Default)]
pub struct Open {
    menu: Option<Item>,
    put: Option<Picking>,
}

/// What "Put on shelf" puts, the channels it may go to, the current one first, and the ticket
/// page that asked, read again once it lands.
struct Picking {
    what: Put,
    to: Vec<(Channel, String)>,
    ticket: Option<u64>,
}

/// The channel's Shelf control: opens its shelf, or closes it when it is on top. With a thread or
/// ticket opened from it on top, the shelf under comes back.
pub(crate) fn toggle(st: &mut State, channel: Channel, name: String) {
    let ours = |s: &Screen| matches!(s, Screen::Shelf(s) if s.channel == channel);
    let open: Vec<&Screen> = st.open().collect();
    let top = open.last().is_some_and(|s| ours(s));
    let under = open.len() >= 2 && ours(open[open.len() - 2]);
    if top || under {
        return super::back(st);
    }
    let Some(origin) = st.kept() else { return };
    st.channel_more = false;
    super::open_thread(
        st,
        Screen::Shelf(Shelf {
            channel,
            name,
            origin,
            read: Read::Loading,
        }),
    );
    reread(st, st.next - 1);
}

/// Reads the shelf at stack id `at` again. A read that fails keeps a shelf already drawn.
fn reread(st: &mut State, at: u64) {
    let Some(Screen::Shelf(s)) = st.screens.iter().find(|(i, _)| *i == at).map(|(_, s)| s) else {
        return;
    };
    let (origin, channel) = (s.origin.clone(), s.channel.clone());
    super::run(
        st,
        move |f| client::get(f, &origin, &channel),
        move |st, answer, _: &mut Tx| {
            if let Some((_, Screen::Shelf(s))) = st.screens.iter_mut().find(|(i, _)| *i == at) {
                match answer {
                    Ok(shelf) => s.read = Read::Ready(shelf),
                    Err(_) if matches!(s.read, Read::Ready(_)) => {}
                    Err(_) => s.read = Read::Failed,
                }
            }
        },
    );
}

/// Reads every open shelf of `channel` again.
fn refresh(st: &mut State, channel: &Channel) {
    let ids: Vec<u64> = st
        .screens
        .iter()
        .filter(|(_, s)| matches!(s, Screen::Shelf(s) if s.channel == *channel))
        .map(|(i, _)| *i)
        .collect();
    for at in ids {
        reread(st, at);
    }
}

/// Marks each open channel whose shelf is on top, so its Shelf glyph shows pressed.
pub(super) fn sync(st: &mut State) -> bool {
    let top = match st.top() {
        Screen::Shelf(s) => Some(s.channel.clone()),
        _ => None,
    };
    let mut changed = false;
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s {
            let on = matches!((&top, &c.place), (Some(t), Place::Channel(p, _)) if t == p);
            changed |= c.shelf_open != on;
            c.shelf_open = on;
        }
    }
    changed
}

pub fn view(s: &Shelf, k: &Kit, back: bool, device: &Device) -> El {
    let in_card = card::on(device);
    let mut bar = card::bar(device);
    if back && !in_card {
        bar = bar.child(icons::back(k));
    }
    let title = if in_card {
        "Shelf".to_owned()
    } else {
        format!("{} shelf", s.name)
    };
    bar = bar.child(card::words(
        card::title(title, device, k).fit(k),
        card::quiet(s.name.clone(), device, k),
    ));
    if in_card {
        bar = bar.child(
            icons::glyph(&CLOSE, "Close")
                .on_press(super::back)
                .build(k)
                .key("shelf-close"),
        );
    }
    col()
        .key("shelf")
        .w_full()
        .h_full()
        .child(bar)
        .children(in_card.then(|| card::rule(device, k)))
        .child(card::follow(
            col()
                .key("shelf-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body(s, k)),
            device,
        ))
}

fn body(s: &Shelf, k: &Kit) -> El {
    let out = col().w_full().pb(16.0);
    let shelf = match &s.read {
        Read::Loading => return out.child(note("Loading", k)),
        Read::Failed => return out.child(note("Could not read it", k)),
        Read::Ready(shelf) => shelf,
    };
    let sections = [
        ("Pinned", &shelf.pinned),
        ("Tickets", &shelf.tickets),
        ("From threads, newest first", &shelf.items),
    ];
    if sections.iter().all(|(_, items)| items.is_empty()) {
        return out.child(note(
            "Nothing is on this shelf. Put a file, a ticket or a link on it from a thread or a ticket.",
            k,
        ));
    }
    // An empty section is not drawn.
    sections
        .into_iter()
        .filter(|(_, items)| !items.is_empty())
        .fold(out, |out, (head, items)| {
            let section = col().w_full().child(
                text(head)
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .wrap()
                    .role("heading")
                    .px(16.0)
                    .pt(12.0)
                    .pb(2.0),
            );
            out.child(
                items
                    .iter()
                    .fold(section, |c, item| c.child(line(item, &s.origin, k))),
            )
        })
}

/// The item's kind as a glyph and a word.
fn kind(item: &Item) -> (&'static Icon, &'static str) {
    match item.kind.as_str() {
        "file" => (&FILE, "File"),
        "ticket" => (&TICKETS, "Ticket"),
        _ => (&LINK, "Link"),
    }
}

/// The line under a row's title: a ticket's id, state and lane or time; any other item's who
/// added it and when; and on a pinned one who pinned it.
pub(super) fn under(item: &Item) -> String {
    let mut out = if item.kind == "ticket" {
        let state = item.state.as_deref().unwrap_or("unknown");
        let last = match &item.lane {
            Some(lane) if state == "running" => lane.clone(),
            _ => super::when(item.at),
        };
        format!("{} · {state} · {last}", item.reference)
    } else {
        format!("{} · {}", home::name(&item.by), super::when(item.at))
    };
    if let Some(by) = &item.pinned_by {
        out += &format!(" · Pinned by {}", home::name(by));
    }
    out
}

/// A row: the kind's glyph, the title and the kind in grey, the line under, and the item's ⋯.
fn line(item: &Item, origin: &str, k: &Kit) -> El {
    let (glyph, word) = kind(item);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(
                    text(item.title.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text(word).font(k.ty.small).color(k.c.text_faint)),
        )
        .child(text(under(item)).font(k.ty.small).color(k.c.text_muted).wrap());
    let id = item.id;
    let pressed = item.clone();
    let origin = origin.to_owned();
    let press = row()
        .key(format!("shelf-row-{id}"))
        .grow(1.0)
        .min_w(0.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .role("button")
        .label(format!("{}, {word}", item.title))
        .child(icons::mark(glyph, 18.0, k.c.text_muted))
        .child(words)
        .on_press(move |st: &mut State, tx: &mut Tx| open(st, &origin, &pressed, tx));
    let menu = item.clone();
    let more = icons::glyph(&MORE, "More")
        .on_press(move |st: &mut State| st.shelf.menu = Some(menu.clone()))
        .build(k)
        .key(format!("shelf-more-{id}"));
    row()
        .w_full()
        .pl(16.0)
        .pr(4.0)
        .gap(4.0)
        .center_y()
        .child(press)
        .child(
            Menu::new(format!("shelf-menu-{id}"))
                .trigger(more)
                .open(false)
                .build_trigger(k),
        )
}

/// A row pressed: a file opens in the console's viewer, a link at its address, a ticket as the
/// side card from 900 points and as its page under.
fn open(st: &mut State, origin: &str, item: &Item, tx: &mut Tx) {
    match item.kind.as_str() {
        "file" => {
            if let Ok(id) = item.reference.parse() {
                crate::platform::open_url(tx, &files::viewer(origin, id));
            }
        }
        "ticket" if st.width.get() >= super::WIDE => ticket::open_card(st, item.reference.clone()),
        "ticket" => ticket::open(st, item.reference.clone()),
        _ => crate::platform::open_url(tx, &item.reference),
    }
}

/// Asks where to put `what`: the current channel first, then General and each piece of work.
/// `ticket` is the page that asked, read again once the write lands.
pub(super) fn ask(st: &mut State, what: Put, ticket: Option<u64>) {
    let mut to = Vec::new();
    if let Some(now) = current(st) {
        to.push(now);
    }
    to.push((Channel::General, "General".to_owned()));
    if let Some(nav) = home::nav_now(st) {
        for w in &nav.works {
            to.push((Channel::Work(w.slug.clone()), format!("#{}", w.slug)));
        }
    }
    let mut seen = Vec::new();
    to.retain(|(c, _)| {
        let new = !seen.contains(c);
        seen.push(c.clone());
        new
    });
    st.shelf.put = Some(Picking { what, to, ticket });
}

/// The first web address in a post's words, with its title: a Markdown link's words, else the
/// address without its scheme. "Put on shelf" on a post puts it.
pub(super) fn first_link(words: &str) -> Option<(String, String)> {
    let at = ["https://", "http://"].iter().filter_map(|s| words.find(s)).min()?;
    let end = words[at..]
        .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '<' | '"'))
        .map_or(words.len(), |e| at + e);
    let url = words[at..end].trim_end_matches(['.', ',', ';', ':', '!', '?']).to_owned();
    let title = words[..at]
        .strip_suffix("](")
        .and_then(|before| before.rfind('[').map(|o| before[o + 1..].trim().to_owned()))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| url.split_once("://").map_or(url.clone(), |(_, rest)| rest.to_owned()));
    Some((url, title))
}

/// The channel open under the screen drawn: a shelf's, a channel's, or an open thread's.
fn current(st: &State) -> Option<(Channel, String)> {
    let label = |c: &Channel| match c {
        Channel::General => "General".to_owned(),
        Channel::Work(slug) => format!("#{slug}"),
    };
    st.open().collect::<Vec<_>>().into_iter().rev().find_map(|s| {
        let c = match s {
            Screen::Shelf(s) => s.channel.clone(),
            Screen::Channel(c) => match &c.place {
                Place::Channel(c, _) => c.clone(),
                Place::Role(_) => return None,
            },
            Screen::Thread(t) => match &t.read {
                super::thread::Read::Ready(t) => match &t.work {
                    Some(slug) => Channel::Work(slug.clone()),
                    None => Channel::General,
                },
                _ => return None,
            },
            _ => return None,
        };
        let l = label(&c);
        Some((c, l))
    })
}

/// The item's ⋯ menu and the "Put on shelf" picker.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if let Some(item) = &st.shelf.menu {
        let pinned = item.pinned_by.is_some();
        let id = item.id;
        let channel = shelf_of(st, id);
        let again = channel.clone();
        Menu::new(format!("shelf-menu-{id}"))
            .open(true)
            .on_close(|st: &mut State| st.shelf.menu = None)
            .item(
                MenuItem::new(if pinned { "Unpin" } else { "Pin" })
                    .key("shelf-pin")
                    .on_select(move |st: &mut State| {
                        st.shelf.menu = None;
                        send(st, channel.clone(), Act::Pin(id, !pinned), None, false);
                    }),
            )
            .item(
                MenuItem::new("Remove from shelf")
                    .key("shelf-remove")
                    .on_select(move |st: &mut State| {
                        st.shelf.menu = None;
                        send(st, again.clone(), Act::Remove(id), None, false);
                    }),
            )
            .build_overlay(k, layer);
    }
    let Some(p) = &st.shelf.put else { return };
    let mut list = col().key("shelf-to").w_full().gap(2.0);
    for (c, shown) in &p.to {
        let key = match c {
            Channel::General => "shelf-to-general".to_owned(),
            Channel::Work(slug) => format!("shelf-to-{slug}"),
        };
        let c = c.clone();
        list = list.child(
            rune_kit::Button::new(shown.clone())
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| {
                    let Some(p) = st.shelf.put.take() else { return };
                    send(st, Some(c.clone()), Act::Put(p.what), p.ticket, false);
                })
                .build(k)
                .key(key)
                .w_full(),
        );
    }
    Dialog::new("shelf-put", "Put on shelf")
        .open(true)
        .width(320.0)
        .fit()
        .child(
            col()
                .child(list)
                .scroll(ScrollSpec::default())
                .w_full()
                .max_h(360.0),
        )
        .on_close(|st: &mut State| st.shelf.put = None)
        .build(k, layer);
}

/// The channel of the open shelf that holds item `id`.
fn shelf_of(st: &State, id: u64) -> Option<Channel> {
    st.open().find_map(|s| match s {
        Screen::Shelf(s) => match &s.read {
            Read::Ready(shelf)
                if [&shelf.pinned, &shelf.tickets, &shelf.items]
                    .iter()
                    .any(|items| items.iter().any(|i| i.id == id)) =>
            {
                Some(s.channel.clone())
            }
            _ => None,
        },
        _ => None,
    })
}

/// A write to a shelf.
#[derive(Clone)]
enum Act {
    Pin(u64, bool),
    Remove(u64),
    Put(Put),
}

/// Sends `act`; `channel` is the shelf it changes, read again once it lands, and `ticket` the
/// page that asked. `again` when it is the one sent by itself after sign-in.
fn send(st: &mut State, channel: Option<Channel>, act: Act, ticket: Option<u64>, again: bool) {
    let Some(origin) = st.kept() else { return };
    let (to, sent) = (channel.clone(), act.clone());
    let work = move |f: &dyn crate::client::Fetch| match (&sent, &to) {
        (Act::Pin(id, pinned), _) => client::pin(f, &origin, *id, *pinned),
        (Act::Remove(id), _) => client::remove(f, &origin, *id),
        (Act::Put(what), Some(to)) => client::put(f, &origin, to, what),
        (Act::Put(_), None) => Err(WriteError::Refused("No channel to put it on".into())),
    };
    let (c, a) = (channel.clone(), act.clone());
    let done_ = move |st: &mut State, answer, tx: &mut Tx| done(st, c, a, ticket, answer, again, tx);
    if !super::run(st, work, done_) {
        done(st, channel, act, ticket, Err(WriteError::NoAnswer), again, &mut Tx::default());
    }
}

fn done(
    st: &mut State,
    channel: Option<Channel>,
    act: Act,
    ticket: Option<u64>,
    answer: Result<Written, WriteError>,
    again: bool,
    tx: &mut Tx,
) {
    match answer {
        Ok(w) => {
            super::attach::notice(st, w.text, tx);
            if let Some(c) = &channel {
                refresh(st, c);
            }
            if let Some(at) = ticket {
                ticket::refresh(st, at);
            }
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    send(st, channel, act, ticket, true);
                } else {
                    super::attach::notice(st, WriteError::SignIn.line(), &mut Tx::default());
                }
            });
            super::signin::refused(st, then);
        }
        Err(e) => super::attach::notice(st, e.line(), tx),
    }
}

/// What the tests wait on: the shelf on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::Shelf(s) if !matches!(s.read, Read::Loading))
}

#[cfg(test)]
mod tests;
