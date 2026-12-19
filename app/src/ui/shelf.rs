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
    /// The newest read asked for: an older one landing after it is dropped.
    seq: u64,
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
    /// A post with several links asks which one first; empty once it is chosen.
    links: Vec<Put>,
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
            seq: 0,
        }),
    );
    reread(st, st.next - 1);
}

/// Reads the shelf at stack id `at` again. A read that fails keeps a shelf already drawn.
fn reread(st: &mut State, at: u64) {
    let Some(Screen::Shelf(s)) = st.screens.iter_mut().find(|(i, _)| *i == at).map(|(_, s)| s) else {
        return;
    };
    s.seq += 1;
    let (origin, channel, seq) = (s.origin.clone(), s.channel.clone(), s.seq);
    super::run(
        st,
        move |f| client::get(f, &origin, &channel),
        move |st, answer, _: &mut Tx| {
            if let Some((_, Screen::Shelf(s))) = st.screens.iter_mut().find(|(i, _)| *i == at) {
                if s.seq != seq {
                    return;
                }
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

/// The line under a row's title: a ticket's id, state and lane or time; then, on every item,
/// who added it and when; and on a pinned one who pinned it.
pub(super) fn under(item: &Item) -> String {
    let mut out = if item.kind == "ticket" {
        let state = item.state.as_deref().unwrap_or("unknown");
        let last = match &item.lane {
            Some(lane) if state == "running" => lane.clone(),
            _ => super::when(item.at),
        };
        format!(
            "{} · {state} · {last} · {} · {}",
            item.reference,
            home::name(&item.by),
            super::when(item.at)
        )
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

/// Where a row goes.
#[derive(Debug, PartialEq)]
pub(super) enum Dest {
    /// A file's viewer or a link's address, in the browser.
    Url(String),
    Ticket(String),
}

/// Where `item` opens: a file in the console's viewer, a link at its address, a ticket as itself.
pub(super) fn dest(origin: &str, item: &Item) -> Option<Dest> {
    match item.kind.as_str() {
        "file" => Some(Dest::Url(files::viewer(origin, item.reference.parse().ok()?))),
        "ticket" => Some(Dest::Ticket(item.reference.clone())),
        _ => Some(Dest::Url(item.reference.clone())),
    }
}

/// A row pressed: a file or link opens outside, a ticket as the side card from 900 points and as
/// its page under.
fn open(st: &mut State, origin: &str, item: &Item, tx: &mut Tx) {
    match dest(origin, item) {
        Some(Dest::Url(url)) => crate::platform::open_url(tx, &url),
        Some(Dest::Ticket(id)) if st.width.get() >= super::WIDE => ticket::open_card(st, id),
        Some(Dest::Ticket(id)) => ticket::open(st, id),
        None => {}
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
    st.shelf.put = Some(Picking {
        what,
        links: Vec::new(),
        to,
        ticket,
    });
}

/// The Markdown link opening at `cs[at]`, `[`: its address, its words and where it ends.
fn markdown_link(cs: &[char], code: &[bool], at: usize) -> Option<(String, String, usize)> {
    let close = (at + 1..cs.len()).find(|&j| cs[j] == ']' || code[j])?;
    if cs[close] != ']' || code[close] || cs.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut depth = 0;
    let end = (close + 1..cs.len()).find(|&j| {
        match cs[j] {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;
    let url: String = cs[close + 2..end].iter().collect();
    let url = url.split_whitespace().next().unwrap_or("").to_owned();
    let title: String = cs[at + 1..close].iter().collect();
    Some((url, title.trim().to_owned(), end + 1))
}

/// "Put on shelf" for a post's `links`: the one link, or a choice among them first.
pub(super) fn ask_links(st: &mut State, mut links: Vec<Put>) {
    let Some(first) = links.first().cloned() else { return };
    ask(st, first, None);
    if let (true, Some(p)) = (links.len() > 1, st.shelf.put.as_mut()) {
        p.links = std::mem::take(&mut links);
    }
}

/// The web addresses in a post's words, in order, each with its title: a Markdown link's words,
/// else the address without its scheme. Code (fenced or inline) holds none, a Markdown link's
/// address may hold balanced parentheses, and a bare address does not end on a stray `)`.
pub(super) fn links(words: &str) -> Vec<(String, String)> {
    let cs: Vec<char> = words.chars().collect();
    let mut code = vec![false; cs.len()];
    let (mut i, mut fenced) = (0, false);
    while i < cs.len() {
        let line_start = i == 0 || cs[i - 1] == '\n';
        if cs[i] == '`' {
            let n = cs[i..].iter().take_while(|c| **c == '`').count();
            if n >= 3 && line_start || fenced {
                if n >= 3 {
                    fenced = !fenced;
                }
                code[i..i + n.max(1)].fill(true);
                i += n.max(1);
                continue;
            }
            // An inline span runs to the next run of as many backticks, else is plain text.
            let close = (i + n..cs.len()).find(|&j| {
                cs[j] == '`' && cs[j..].iter().take_while(|c| **c == '`').count() == n
            });
            if let Some(j) = close {
                code[i..j + n].fill(true);
                i = j + n;
            } else {
                i += n;
            }
            continue;
        }
        code[i] = fenced;
        i += 1;
    }
    let web = |at: usize| {
        ["https://", "http://"]
            .iter()
            .any(|s| cs[at..].iter().take(s.len()).copied().eq(s.chars()))
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |url: String, title: Option<String>| {
        if out.iter().all(|(u, _)| *u != url) {
            let title = title.filter(|t| !t.is_empty()).unwrap_or_else(|| {
                url.split_once("://").map_or(url.clone(), |(_, rest)| rest.to_owned())
            });
            out.push((url, title));
        }
    };
    let mut i = 0;
    while i < cs.len() {
        if code[i] {
            i += 1;
            continue;
        }
        let link = if cs[i] == '[' { markdown_link(&cs, &code, i) } else { None };
        if let Some((url, title, end)) = link {
            if url.starts_with("https://") || url.starts_with("http://") {
                add(url, Some(title));
            }
            i = end;
            continue;
        }
        if web(i) {
            let end = (i..cs.len())
                .find(|&j| cs[j].is_whitespace() || matches!(cs[j], '<' | '>' | '"') || code[j])
                .unwrap_or(cs.len());
            let mut url: String = cs[i..end].iter().collect();
            loop {
                let before = url.len();
                url = url.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_owned();
                let (o, c) = (url.matches('(').count(), url.matches(')').count());
                if c > o && url.ends_with(')') {
                    url.pop();
                }
                if url.len() == before {
                    break;
                }
            }
            add(url, None);
            i = end;
            continue;
        }
        i += 1;
    }
    out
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
    if !p.links.is_empty() {
        for (i, put) in p.links.iter().enumerate() {
            let Put::Link { url, title } = put else { continue };
            let chosen = put.clone();
            list = list.child(
                rune_kit::Button::new(format!("{title} · {url}"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State| {
                        if let Some(p) = &mut st.shelf.put {
                            p.what = chosen.clone();
                            p.links.clear();
                        }
                    })
                    .build(k)
                    .key(format!("shelf-link-{i}"))
                    .w_full(),
            );
        }
        return picker(list, "Which link?", layer, k);
    }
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
    picker(list, "Put on shelf", layer, k);
}

fn picker(list: El, title: &str, layer: &mut Vec<El>, k: &Kit) {
    Dialog::new("shelf-put", title)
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
