//! A channel's or a Direct conversation's shelf (console-api.md, The channel's shelf): its
//! Pinned, Tickets and "From threads, newest first" sections, each row opening its file, link or
//! ticket, with Pin or Unpin and "Remove from shelf" under the row's ⋯; and "Put on shelf", which
//! asks for a channel or a Direct conversation, the current one first, and puts a ticket or a
//! post's link there. From 900 points the shelf is a card in the right pane, as a thread is
//! (`rail` in `ui.rs`), and the header's Shelf glyph shows pressed while it is on top; under 900
//! it opens as a screen of its own (app.md, The shelf). The writes are session writes
//! (`client::shelf`).

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, Tx, col, row, text};
use rune_kit::{Kit, Menu, MenuItem};

use super::channel::Place;
use super::destination_picker::{self, Choice, Picker, Sign};
use super::icons::{self, CLOSE, FILE, LINK, MORE, TICKETS};
use super::settings::note;
use super::{Device, Screen, State, card, home, ticket};
use crate::client::files;
use crate::client::picture::{WriteError, Written};
use crate::client::shelf::{self as client, Item, Of, Put};
use crate::client::topics::Channel;
use crate::ui::Fit as _;
use rune::Icon;

pub(crate) struct Shelf {
    pub(super) of: Of,
    /// The channel's or the role's name, under the title in a card.
    name: String,
    origin: String,
    read: Read,
    /// The newest read asked for: an older one landing after it is dropped.
    seq: u64,
    reading: bool,
    /// How far its rows are scrolled, once laid out: an image opened over it returns there.
    pub(super) scroll: Rc<Cell<Option<f32>>>,
}

enum Read {
    Loading,
    Ready(client::Shelf),
    Failed,
}

/// The shelf's menus: the item whose ⋯ is open, and the destination picker of "Put on shelf".
#[derive(Default)]
pub(crate) struct Open {
    menu: Option<Item>,
    put: Option<Picking>,
}

/// What "Put on shelf" puts, the shelves it may go to in the picker's order (the current one
/// first), and the ticket page that asked, read again once it lands.
struct Picking {
    what: Put,
    /// A post with several links asks which one first; empty once it is chosen.
    links: Vec<Put>,
    to: Vec<Of>,
    ticket: Option<u64>,
}

/// The header's Shelf control: opens its shelf, or closes it when it is on top. With a thread or
/// ticket opened from it on top, the shelf under comes back.
pub(crate) fn toggle(st: &mut State, of: Of, name: String) {
    let ours = |s: &Screen| matches!(s, Screen::Shelf(s) if s.of == of);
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
            of,
            name,
            origin,
            read: Read::Loading,
            seq: 0,
            reading: false,
            scroll: Rc::default(),
        }),
    );
    reread(st, st.next - 1);
}

/// Reads the shelf at stack id `at` again. A read that fails keeps a shelf already drawn, and a
/// read that lands after a newer one was asked for is dropped.
fn reread(st: &mut State, at: u64) {
    let Some((origin, of, seq)) = begin(st, at) else {
        return;
    };
    super::run(
        st,
        move |f| client::get(f, &origin, &of),
        move |st, answer, _: &mut Tx| land(st, at, seq, answer),
    );
}

/// Counts a read of the shelf at `at`: what it reads and its number.
fn begin(st: &mut State, at: u64) -> Option<(String, Of, u64)> {
    let Some(Screen::Shelf(s)) = st
        .screens
        .iter_mut()
        .find(|(i, _)| *i == at)
        .map(|(_, s)| s)
    else {
        return None;
    };
    s.seq += 1;
    s.reading = true;
    Some((s.origin.clone(), s.of.clone(), s.seq))
}

/// Read number `seq` of the shelf at `at` answered.
fn land(
    st: &mut State,
    at: u64,
    seq: u64,
    answer: Result<client::Shelf, crate::client::ReadError>,
) {
    if let Some((_, Screen::Shelf(s))) = st.screens.iter_mut().find(|(i, _)| *i == at) {
        if s.seq != seq {
            return;
        }
        s.reading = false;
        match answer {
            Ok(shelf) => s.read = Read::Ready(shelf),
            Err(_) if matches!(s.read, Read::Ready(_)) => {}
            Err(_) => s.read = Read::Failed,
        }
    }
}

/// Refresh a visible Direct shelf on the normal schedule, one read at a time.
pub(super) fn tick(st: &mut State) -> bool {
    let id = *st.nav.top();
    if matches!(st.top(), Screen::Shelf(s) if matches!(s.of, Of::Direct(_)) && !s.reading) {
        reread(st, id);
        true
    } else {
        false
    }
}

/// Reads every open shelf of `of` again.
fn refresh(st: &mut State, of: &Of) {
    let ids: Vec<u64> = st
        .screens
        .iter()
        .filter(|(_, s)| matches!(s, Screen::Shelf(s) if s.of == *of))
        .map(|(i, _)| *i)
        .collect();
    for at in ids {
        reread(st, at);
    }
}

/// Whose shelf a channel's or a role's page opens.
pub(super) fn of(place: &Place) -> Of {
    match place {
        Place::Channel(channel, _) => Of::Channel(channel.clone()),
        Place::Role(role) => Of::Direct(role.clone()),
    }
}

/// Marks each open page whose shelf is on top, so its Shelf glyph shows pressed.
pub(super) fn sync(st: &mut State) -> bool {
    let top = match st.top() {
        Screen::Shelf(s) => Some(s.of.clone()),
        _ => None,
    };
    let mut changed = false;
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s {
            let on = top.as_ref() == Some(&of(&c.place));
            changed |= c.shelf_open != on;
            c.shelf_open = on;
        }
    }
    changed
}

pub(crate) fn view(s: &Shelf, k: &Kit, back: bool, device: &Device) -> El {
    let in_card = card::on(device);
    let scroll = Rc::clone(&s.scroll);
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
                .on_scroll_offset(move |at: ScrollPos| scroll.set(Some(at.offset[1])))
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
                    text(item.title())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text(word).font(k.ty.small).color(k.c.text_faint)),
        )
        .child(
            text(under(item))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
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
        .label(format!("{}, {word}", item.title()))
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
#[derive(Debug)]
pub(super) enum Dest {
    /// A file's viewer or a link's address, in the browser.
    Url(String),
    Ticket(String),
    Image(
        crate::client::files::File,
        fn(&mut State, String, &crate::client::files::File),
    ),
    /// A file the app draws itself.
    Text(crate::client::files::File),
    Link(String),
}

impl PartialEq for Dest {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Url(a), Self::Url(b))
            | (Self::Ticket(a), Self::Ticket(b))
            | (Self::Link(a), Self::Link(b)) => a == b,
            (Self::Image(a, _), Self::Image(b, _)) | (Self::Text(a), Self::Text(b)) => a == b,
            _ => false,
        }
    }
}

/// Where `item` opens: an image or a short text file on the app's own screens, another file in
/// the console's viewer, a link at its address, a ticket as itself.
pub(super) fn dest(origin: &str, item: &Item) -> Option<Dest> {
    match item.kind.as_str() {
        "file" => {
            if let Some(file) = item.file() {
                if file.removed || file.missing {
                    return None;
                }
                if file.image().is_some() {
                    return Some(Dest::Image(file, super::image::open));
                }
                if file.reads_in_app() {
                    return Some(Dest::Text(file));
                }
            }
            Some(Dest::Url(files::viewer(
                origin,
                item.reference.parse().ok()?,
            )))
        }
        "ticket" => Some(Dest::Ticket(item.reference.clone())),
        _ => Some(Dest::Link(item.reference.clone())),
    }
}

/// A row pressed: an image or a short text file on a screen of its own, another file or a link
/// outside, a ticket as the side card from 900 points and as its page under.
pub(super) fn open(st: &mut State, origin: &str, item: &Item, tx: &mut Tx) {
    match dest(origin, item) {
        Some(Dest::Url(url)) => crate::platform::open_url(st, tx, &url),
        Some(Dest::Link(url)) => super::links::press(st, &url, tx),
        Some(Dest::Image(file, open)) => open(st, origin.to_owned(), &file),
        Some(Dest::Text(file)) => super::text_file::open(st, origin.to_owned(), &file),
        Some(Dest::Ticket(id)) if st.width.get() >= super::WIDE => ticket::open_card(st, id),
        Some(Dest::Ticket(id)) => ticket::open(st, id),
        None => {}
    }
}

/// Asks where to put `what`: General and each piece of work, then each configured role's Direct
/// shelf. The current one is the first row (D-1566-1): from a role's Direct conversation "Direct"
/// comes before "Channels" with that role first; a retired role's moves no row. `ticket` is the page that asked, read again once the write lands.
pub(super) fn ask(st: &mut State, what: Put, ticket: Option<u64>, tx: &mut Tx) {
    let current = current(st);
    let mut channels = vec![Channel::General];
    let mut roles: Vec<String> = Vec::new();
    if let Some(nav) = home::nav_now(st) {
        channels.extend(nav.works.iter().map(|w| Channel::Work(w.slug.clone())));
        roles.extend(nav.role_ids().into_iter().map(str::to_owned));
    }
    let mut direct_first = false;
    match current {
        Some(Of::Channel(c)) => {
            channels.retain(|other| *other != c);
            channels.insert(0, c);
        }
        Some(Of::Direct(role)) => {
            if let Some(at) = roles.iter().position(|r| *r == role) {
                roles[..=at].rotate_right(1);
                direct_first = true;
            }
        }
        None => {}
    }
    let channels = channels.into_iter().map(Of::Channel);
    let roles = roles.into_iter().map(Of::Direct);
    let to = if direct_first {
        roles.chain(channels).collect()
    } else {
        channels.chain(roles).collect()
    };
    st.shelf.put = Some(Picking {
        what,
        links: Vec::new(),
        to,
        ticket,
    });
    destination_picker::reset(st, Some(tx));
}

/// "Put on shelf" for a post's `links`: the one link, or a choice among them first.
pub(super) fn ask_links(st: &mut State, mut links: Vec<Put>, tx: &mut Tx) {
    let Some(first) = links.first().cloned() else {
        return;
    };
    ask(st, first, None, tx);
    if let (true, Some(p)) = (links.len() > 1, st.shelf.put.as_mut()) {
        p.links = std::mem::take(&mut links);
    }
}

/// The web addresses in a post's words, in order, each with its title: a Markdown link's words,
/// else the address without its scheme. Read as the rendered post is read (CommonMark), so code
/// of any form (fenced with backticks or tildes, indented, or inline) holds none, a link's
/// address may be in angle brackets or hold balanced parentheses, and a bare address does not
/// end on a stray `)`.
pub(super) fn links(words: &str) -> Vec<(String, String)> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |url: String, title: Option<String>| {
        let web = url.starts_with("https://") || url.starts_with("http://");
        if web && out.iter().all(|(u, _)| *u != url) {
            let title = title
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty() && *t != url);
            let title = title.unwrap_or_else(|| {
                url.split_once("://")
                    .map_or(url.clone(), |(_, rest)| rest.to_owned())
            });
            out.push((url, title));
        }
    };
    // The text since the last event that was not text, scanned for bare addresses.
    let mut run = String::new();
    let mut link: Option<(String, String)> = None;
    let mut code = false;
    let flush = |run: &mut String, add: &mut dyn FnMut(String, Option<String>)| {
        for url in bare(run) {
            add(url, None);
        }
        run.clear();
    };
    for event in Parser::new(words) {
        match event {
            Event::Text(t) if link.is_some() => {
                if let Some((_, title)) = &mut link {
                    title.push_str(&t);
                }
            }
            Event::Text(t) if !code => run.push_str(&t),
            Event::Code(t) => {
                flush(&mut run, &mut add);
                if let Some((_, title)) = &mut link {
                    title.push_str(&t);
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                flush(&mut run, &mut add);
                link = Some((dest_url.to_string(), String::new()));
            }
            Event::End(TagEnd::Link) => {
                if let Some((url, title)) = link.take() {
                    add(url, Some(title));
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut run, &mut add);
                code = true;
            }
            Event::End(TagEnd::CodeBlock) => code = false,
            Event::SoftBreak | Event::HardBreak if link.is_none() && !code => run.push('\n'),
            _ => flush(&mut run, &mut add),
        }
    }
    flush(&mut run, &mut add);
    out
}

/// The bare web addresses in `text`, each ending before whitespace, with trailing punctuation
/// and an unmatched `)` left off.
fn bare(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = ["https://", "http://"]
        .iter()
        .filter_map(|s| rest.find(s))
        .min()
    {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
            .unwrap_or(tail.len());
        let mut url = tail[..end].to_owned();
        loop {
            let before = url.len();
            url = url
                .trim_end_matches(['.', ',', ';', ':', '!', '?'])
                .to_owned();
            if url.matches(')').count() > url.matches('(').count() && url.ends_with(')') {
                url.pop();
            }
            if url.len() == before {
                break;
            }
        }
        out.push(url);
        rest = &tail[end..];
    }
    out
}

/// The shelf of the place open under the screen drawn: a shelf's, a channel's or a role's page,
/// or an open thread's.
fn current(st: &State) -> Option<Of> {
    st.open()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .find_map(|s| {
            Some(match s {
                Screen::Shelf(s) => s.of.clone(),
                Screen::Channel(c) => of(&c.place),
                Screen::Thread(t) => match &t.read {
                    super::thread::Read::Ready(t) => match (&t.work, t.direct_role()) {
                        (Some(slug), _) => Of::Channel(Channel::Work(slug.clone())),
                        (None, Some(role)) => Of::Direct(role.to_owned()),
                        (None, None) => Of::Channel(Channel::General),
                    },
                    _ => return None,
                },
                _ => return None,
            })
        })
}

/// The item's ⋯ menu.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    if let Some(item) = &st.shelf.menu {
        let pinned = item.pinned_by.is_some();
        let id = item.id;
        let of = shelf_of(st, id);
        let again = of.clone();
        Menu::new(format!("shelf-menu-{id}"))
            .open(true)
            .on_close(|st: &mut State| st.shelf.menu = None)
            .item(
                MenuItem::new(if pinned { "Unpin" } else { "Pin" })
                    .key("shelf-pin")
                    .on_select(move |st: &mut State| {
                        st.shelf.menu = None;
                        send(st, of.clone(), Act::Pin(id, !pinned), None, false);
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
}

/// Whether "Put on shelf" or its "Which link?" is open.
pub(super) fn picking(st: &State) -> bool {
    st.shelf.put.is_some()
}

pub(super) fn close_picker(st: &mut State) {
    st.shelf.put = None;
}

/// The "Put on shelf" picker while it is open, on "Which link?" while a post's links wait for
/// the choice.
pub(super) fn destinations(st: &State) -> Option<Picker> {
    let p = st.shelf.put.as_ref()?;
    let picker = |title, field, groups| Picker {
        title,
        key: "shelf-put",
        list: "shelf-to",
        field,
        groups,
    };
    if !p.links.is_empty() {
        let rows = p.links.iter().enumerate().filter_map(|(i, put)| {
            let Put::Link { url, title } = put else {
                return None;
            };
            let chosen = put.clone();
            Some(Choice {
                key: format!("shelf-link-{i}"),
                name: format!("{title} · {url}"),
                finds: vec![title.clone(), url.clone()],
                sign: Sign::None,
                pick: Rc::new(move |st: &mut State, tx: &mut Tx| {
                    if let Some(p) = &mut st.shelf.put {
                        p.what = chosen.clone();
                        p.links.clear();
                    }
                    destination_picker::reset(st, Some(tx));
                }),
            })
        });
        return Some(picker(
            "Which link?",
            "Filter links",
            vec![("Channels", rows.collect())],
        ));
    }
    let works = home::nav_now(st)
        .map(|n| n.works.as_slice())
        .unwrap_or_default();
    // The groups come in the order their first rows do.
    let mut groups: Vec<(&'static str, Vec<Choice>)> = Vec::new();
    for of in &p.to {
        let (heading, key, name, sign) = match of {
            Of::Channel(Channel::General) => (
                "Channels",
                "shelf-to-general".to_owned(),
                "General".to_owned(),
                Sign::Channel(&super::icons::HASH),
            ),
            Of::Channel(Channel::Work(slug)) => {
                let name = works
                    .iter()
                    .find(|w| w.slug == *slug)
                    .map_or(slug.as_str(), |w| w.name.as_str());
                let sign = Sign::Channel(home::channel_sign());
                (
                    "Channels",
                    format!("shelf-to-{slug}"),
                    name.to_owned(),
                    sign,
                )
            }
            // No slug holds an "@", so a role's key is never a channel's.
            Of::Direct(role) => (
                "Direct",
                format!("shelf-to-@{role}"),
                home::name(role),
                Sign::Role(role.clone()),
            ),
        };
        // A role is found by its display name or its id.
        let mut finds = vec![name.clone()];
        if let Of::Direct(role) = of {
            finds.push(role.clone());
        }
        let of = of.clone();
        let choice = Choice {
            key,
            finds,
            name,
            sign,
            pick: Rc::new(move |st: &mut State, _: &mut Tx| {
                let Some(p) = st.shelf.put.take() else { return };
                send(st, Some(of.clone()), Act::Put(p.what), p.ticket, false);
            }),
        };
        match groups.iter_mut().find(|(h, _)| *h == heading) {
            Some((_, rows)) => rows.push(choice),
            None => groups.push((heading, vec![choice])),
        }
    }
    Some(picker("Put on shelf", "Filter destinations", groups))
}

/// The channel of the open shelf that holds item `id`.
fn shelf_of(st: &State, id: u64) -> Option<Of> {
    st.open().find_map(|s| match s {
        Screen::Shelf(s) => match &s.read {
            Read::Ready(shelf)
                if [&shelf.pinned, &shelf.tickets, &shelf.items]
                    .iter()
                    .any(|items| items.iter().any(|i| i.id == id)) =>
            {
                Some(s.of.clone())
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

/// Sends `act`; `of` is the shelf it changes, read again once it lands, and `ticket` the
/// page that asked. `again` when it is the one sent by itself after sign-in.
fn send(st: &mut State, of: Option<Of>, act: Act, ticket: Option<u64>, again: bool) {
    let Some(origin) = st.kept() else { return };
    let (to, sent) = (of.clone(), act.clone());
    let work = move |f: &dyn crate::client::Fetch| match (&sent, &to) {
        (Act::Pin(id, pinned), _) => client::pin(f, &origin, *id, *pinned),
        (Act::Remove(id), _) => client::remove(f, &origin, *id),
        (Act::Put(what), Some(to)) => client::put(f, &origin, to, what),
        (Act::Put(_), None) => Err(WriteError::Refused("No shelf to put it on".into())),
    };
    let (c, a) = (of.clone(), act.clone());
    let done_ =
        move |st: &mut State, answer, tx: &mut Tx| done(st, c, a, ticket, answer, again, tx);
    if !super::run(st, work, done_) {
        done(
            st,
            of,
            act,
            ticket,
            Err(WriteError::NoAnswer),
            again,
            &mut Tx::default(),
        );
    }
}

fn done(
    st: &mut State,
    of: Option<Of>,
    act: Act,
    ticket: Option<u64>,
    answer: Result<Written, WriteError>,
    again: bool,
    tx: &mut Tx,
) {
    match answer {
        Ok(w) => {
            super::attach::notice(st, w.text, tx);
            if let Some(c) = &of {
                refresh(st, c);
            }
            if let Some(at) = ticket {
                ticket::refresh(st, at);
            }
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    send(st, of, act, ticket, true);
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
mod direct_tests;
#[cfg(test)]
mod tests;
