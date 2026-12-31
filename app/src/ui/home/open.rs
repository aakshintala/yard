//! Opening and retaining Home places.

use super::*;
use crate::ui;

/// What a press on a row of a role's Direct conversation opens: the thread inside it that holds
/// the post, else the conversation, scrolled to the post `last` when it is a top-level message
/// (app.md, Recent rows; t-1169).
pub(in crate::ui) fn open_direct(
    role: String,
    thread: Option<crate::client::inbox::DirectThread>,
    last: Option<u64>,
) -> Box<dyn Fn(&mut State)> {
    match thread {
        Some(t) => Box::new(move |st: &mut State| {
            let Some(origin) = origin(st) else {
                return;
            };
            ui::thread::open(st, origin, t.id, t.title.clone())
        }),
        None => Box::new(move |st: &mut State| {
            let place = ui::channel::Place::Role(role.clone());
            if matches!(st.top(), Screen::Recent(_)) && st.width.get() < ui::WIDE {
                return ui::channel::open_over_at(st, place, last);
            }
            match last {
                Some(post) => ui::channel::open_at(st, place, post),
                None => ui::channel::open(st, place),
            }
        }),
    }
}

/// Where the place last opened is kept between launches.
pub(super) const PLACE: &str = "place";

/// Keeps `screen` as the place the Mac opens on next launch, if it is one of the left column's
/// places that names a read: a channel, a role, System or Inbox. Stubs are not kept.
pub(in crate::ui) fn keep_place(st: &mut State, screen: &Screen) {
    let kept = match screen {
        Screen::Channel(c) => match &c.place {
            Place::Channel(Channel::General, _) => "general".to_owned(),
            Place::Channel(Channel::Work(slug), _) => format!("work:{slug}"),
            Place::Role(role) => format!("role:{role}"),
        },
        Screen::System(_) => "system".to_owned(),
        Screen::Recent(_) => "recent".to_owned(),
        Screen::Tickets(_) => "tickets".to_owned(),
        Screen::Pages(_) => "pages".to_owned(),
        _ => return,
    };
    let _ = crate::prefs::set(&mut st.prefs, PLACE, &kept);
    // A place the owner opened before the launch open fired is the place: it is not replaced.
    if let Some(home) = find(st) {
        home.opened = true;
    }
}

/// From 900 points, with nothing open beside the left column: opens the place the owner last had
/// open, or General on first run or when that place is gone (console-api.md, "The Mac's shell,
/// from 900px"). Once per launch, at the first frame after the lists land while the window is
/// wide; while a screen is open over Home, such as Settings, it waits for Back. Returns whether it opened one.
pub(in crate::ui) fn open_kept(st: &mut State) -> bool {
    if st.width.get() < ui::WIDE {
        return false;
    }
    if st.depth() != 1 {
        return false;
    }
    let kept = crate::prefs::get::<String>(&st.prefs, PLACE).unwrap_or_default();
    let phone = st.device.phone;
    let Some(home) = find(st) else { return false };
    let Read::Ready(lists) = &home.read else {
        return false;
    };
    if home.opened || home.reading.is_some() {
        return false;
    }
    if !home.waited {
        home.waited = true;
        return true;
    }
    home.opened = true;
    let nav = &lists.nav;
    let pages = nav.pages && !phone;
    let general = Place::Channel(Channel::General, "General".into());
    let place = match kept.split_once(':') {
        Some(("work", slug)) => nav
            .works
            .iter()
            .find(|w| w.slug == slug)
            .map(|w| Place::Channel(Channel::Work(w.slug.clone()), w.name.clone())),
        Some(("role", role)) => nav
            .direct
            .iter()
            .any(|d| d.role == role)
            .then(|| Place::Role(role.to_owned())),
        _ => None,
    };
    match kept.as_str() {
        "system" => ui::system::open(st),
        // Inbox was a place of its own; Recent has it now.
        "recent" | "inbox" => ui::recent::open(st),
        "tickets" => ui::tickets::open(st),
        // Turned off since, Pages is a place that is gone.
        "pages" if pages => ui::pages::open(st),
        // Reports was a place of its own; it is System's tab now.
        "reports" => ui::reports::open(st),
        _ => channel::open(st, place.unwrap_or(general)),
    }
    true
}

pub(in crate::ui) fn open_stub(name: String) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| ui::open_place(st, Screen::Stub(Stub::new(name.clone())))
}
