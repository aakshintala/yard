//! The Mac's own (app.md, On the Mac; D-307-1): the menu bar's commands and their keys, the
//! window's kept size and place, and the Needs you count on the Dock icon, kept current while
//! the window is closed.
//!
//! The menu's commands are next and previous thread, next that needs you, new thread and reply.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::prefs::Prefs;
use rune::{AppHandle, LiveRegion, MenuItem, Tx, WindowPlacement};
use serde::{Deserialize, Serialize};

use super::channel::Place;
use super::{Screen, State, channel, home, text_size, thread};
use crate::client::nav::Nav;
use crate::client::topics::Channel;
use crate::platform;

/// The settings key of the window's last place.
const WINDOW: &str = "window";

/// Which of the menu's commands can run now. The menu is set again when it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Enabled {
    /// Next and previous thread: the screen holds a list of threads.
    pub(crate) walk: bool,
    /// Reply and Find in thread: a thread is open.
    pub(crate) thread: bool,
    pub(crate) back: bool,
    /// Larger text and Smaller text: a step above, and below, the app's text size.
    pub(crate) larger: bool,
    pub(crate) smaller: bool,
}

/// What can run on the screens open in `st`.
pub(crate) fn enabled(st: &State) -> Enabled {
    let (larger, smaller) = text_size::room(st.text_size);
    Enabled {
        walk: list(st).is_some(),
        thread: open_thread(st).is_some(),
        back: st.depth() > 1,
        larger,
        smaller,
    }
}

fn key(shortcut: &str) -> rune::Shortcut {
    shortcut.parse().expect("a shortcut Rune knows")
}

/// The menu bar's items: About and Settings in the app's menu, then a command for each key of
/// D-307-1, point 5.
pub(crate) fn items(on: Enabled) -> Vec<MenuItem<State>> {
    vec![
        MenuItem::about("About Yard", |st: &mut State, _| super::open_about(st)),
        MenuItem::new("Settings…", super::settings::open_from_menu)
            .id("settings")
            .key_equivalent(key("cmd+comma")),
        MenuItem::new("New Thread", new_thread)
            .id("new-thread")
            .menu("File")
            .key_equivalent(key("cmd+n")),
        MenuItem::new("Search", |st: &mut State, _| super::search::open(st))
            .id("search")
            .menu("Edit")
            .key_equivalent(key("cmd+k")),
        MenuItem::new("Find in Thread", |st: &mut State, tx| {
            thread::find_in(st, tx)
        })
        .id("find-in-thread")
        .menu("Edit")
        .key_equivalent(key("cmd+f"))
        .enabled(on.thread),
        // The app's text size (app.md, Text size). Command-+ is Command-Shift-=, the same key.
        MenuItem::new("Larger Text", text_size::larger)
            .id("larger-text")
            .menu("View")
            .key_equivalent(key("cmd+equal"))
            .enabled(on.larger),
        MenuItem::new("Larger Text", text_size::larger)
            .id("larger-text-plus")
            .menu("View")
            .key_equivalent(key("cmd+shift+equal"))
            .alternate()
            .enabled(on.larger),
        MenuItem::new("Smaller Text", text_size::smaller)
            .id("smaller-text")
            .menu("View")
            .key_equivalent(key("cmd+minus"))
            .enabled(on.smaller),
        MenuItem::new("Actual Size", text_size::actual)
            .id("actual-size")
            .menu("View")
            .key_equivalent(key("cmd+0")),
        MenuItem::new("Back", |st: &mut State, _| super::back(st))
            .id("back")
            .menu("Go")
            .key_equivalent(key("cmd+bracketleft"))
            .enabled(on.back),
        MenuItem::new("Previous Thread", |st: &mut State, _| walk(st, -1))
            .id("previous-thread")
            .menu("Go")
            .key_equivalent(key("alt+up"))
            .enabled(on.walk),
        MenuItem::new("Next Thread", |st: &mut State, _| walk(st, 1))
            .id("next-thread")
            .menu("Go")
            .key_equivalent(key("alt+down"))
            .enabled(on.walk),
        MenuItem::new("Next Thread That Needs You", next_needing)
            .id("next-needs-you")
            .menu("Go")
            .key_equivalent(key("alt+shift+down")),
        MenuItem::new("Reply", reply)
            .id("reply")
            .menu("Thread")
            .key_equivalent(key("cmd+r"))
            .enabled(on.thread),
    ]
}

/// Sets the menu again when what can run has changed. Runs each frame.
pub(super) fn sync(st: &mut State) {
    let on = enabled(st);
    if st.menu == Some(on) {
        return;
    }
    st.menu = Some(on);
    if cfg!(target_os = "macos")
        && let Some(handle) = &st.handle
    {
        let _ = handle.set_menu(items(on));
    }
}

/// The open thread's id.
fn open_thread(st: &State) -> Option<u64> {
    match st.conversation_top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    }
}

/// The screen the open thread was reached from, or the one drawn when none is open.
fn base(st: &State) -> &Screen {
    let entries = st.nav.entries();
    match entries {
        [.., below, _] if open_thread(st).is_some() => st.screen(*below),
        _ => st.top(),
    }
}

/// The threads of the list the open thread was reached from, as drawn: a channel's or a role's
/// page, or Needs you. None on Home, System and every other screen.
fn list(st: &State) -> Option<Vec<(u64, String)>> {
    match base(st) {
        Screen::Channel(c) => Some(c.rows.iter().map(|r| (r.id, r.title.clone())).collect()),
        Screen::Recent(r) => Some(super::recent::rows(r)),
        _ => None,
    }
}

/// The thread `by` places from `open` in `list`, which does not wrap; the first when no thread
/// is open.
pub(crate) fn walked(
    list: &[(u64, String)],
    open: Option<u64>,
    by: isize,
) -> Option<&(u64, String)> {
    let at = match open {
        Some(id) => list.iter().position(|(i, _)| *i == id)? as isize + by,
        None => 0,
    };
    usize::try_from(at).ok().and_then(|at| list.get(at))
}

/// Next and previous thread (D-307-1, point 1).
fn walk(st: &mut State, by: isize) {
    let Some(list) = list(st) else {
        return;
    };
    let Some((id, title)) = walked(&list, open_thread(st), by).cloned() else {
        return;
    };
    if let Some(origin) = st.kept() {
        thread::open(st, origin, id, title);
    }
}

/// One entry of Needs you to go to: a thread, or a question inside it, and the thread's title.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stop {
    pub(crate) thread: u64,
    pub(crate) question: Option<u64>,
    pub(crate) title: String,
}

/// The Needs you entry after `open` in `owed`, wrapping at the end, never `open` itself. `open`
/// is the open thread and the post it was last opened at: the entry of the question there, else
/// the thread's own. Every entry opens a thread: Needs you lists no ticket pages.
pub(crate) fn after(owed: &[Stop], open: Option<(u64, Option<u64>)>) -> Option<&Stop> {
    let place = |thread, question| {
        owed.iter()
            .position(|s| s.thread == thread && s.question == question)
    };
    let at = open.and_then(|(id, post)| place(id, post).or_else(|| place(id, None)));
    // A thread open at none of its questions goes to its first.
    let from = match (at, open) {
        (Some(i), _) => i + 1,
        (None, Some((id, _))) => owed.iter().position(|s| s.thread == id).unwrap_or(0),
        (None, None) => 0,
    };
    (0..owed.len())
        .map(|k| (from + k) % owed.len())
        .find(|i| Some(*i) != at)
        .map(|i| &owed[i])
}

/// What Needs you lists, as Home last read it.
fn owed(st: &State) -> Vec<Stop> {
    st.screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Home(home::Home {
                read: home::Read::Ready(lists),
                ..
            }) => lists.needs.as_ref(),
            _ => None,
        })
        .map(|n| {
            let stop = |o: &crate::client::needs_you::Owed| Stop {
                thread: o.id,
                question: o.question,
                title: o.thread_name().to_owned(),
            };
            n.topics.iter().map(stop).collect()
        })
        .unwrap_or_default()
}

/// Next thread that needs you (D-307-1, point 2): a question inside a thread is a stop of its
/// own, at its card.
fn next_needing(st: &mut State, tx: &mut Tx) {
    let open = match st.conversation_top() {
        Screen::Thread(t) => Some((t.id, t.asked)),
        _ => None,
    };
    let Some(stop) = after(&owed(st), open).cloned() else {
        tx.announce("Nothing needs you", LiveRegion::Polite);
        return;
    };
    // It goes to the thread's home; Next and Previous thread keep the place (app.md, On the Mac).
    if let Some(origin) = st.kept() {
        let Stop {
            thread: id,
            question,
            title,
        } = stop;
        super::places::route(st, id, |st| match question {
            Some(post) => thread::open_at(st, origin, id, title, post),
            None => thread::open(st, origin, id, title),
        });
    }
}

/// New thread (D-307-1, point 3): in a channel or a role's page, its box; anywhere else, the
/// box of General, which reads "New thread" as Home's box does.
fn new_thread(st: &mut State, tx: &mut Tx) {
    let direct_about = match st.nav.entries() {
        [.., below, top] => matches!(
            (st.screen(*below), st.screen(*top)),
            (Screen::Channel(c), Screen::Sheet(s)) if c.place == Place::Role(s.role.clone())
        ),
        _ => false,
    };
    if !direct_about && !matches!(base(st), Screen::Channel(_)) {
        channel::open_bare(st, Place::Channel(Channel::General, "General".into()));
    }
    // A thread drawn over the channel goes, so its box shows.
    super::uncover_main(st);
    super::focus_opened(st, tx, "compose-text", true);
}

/// Reply: the reply box of the open thread, quoting the last post.
fn reply(st: &mut State, tx: &mut Tx) {
    thread::quote_last(st, tx);
}

/// The count the Dock icon shows: what needs the owner, which the nav's `needs_you` holds whole,
/// each record that waits to be confirmed once.
pub(crate) fn count(nav: &Nav) -> u32 {
    nav.needs_you
}

/// Shows `n` on the Dock icon, when it is not shown already.
pub(super) fn badge(st: &mut State, n: u32) {
    if st.badge == Some(n) {
        return;
    }
    st.badge = Some(n);
    platform::set_badge(n);
}

/// While the window is closed, the nav is read on Home's schedule all the same, so the count
/// stays current (D-307-1, point 6). Nothing else reads. Returns whether a read started.
pub(super) fn tick_closed(st: &mut State) -> bool {
    st.closed && home::tick_nav(st)
}

/// Ticks [`tick_closed`] on Home's interval until the app quits.
pub(super) fn keep_count_fresh(handle: AppHandle<State>) {
    tick_every(handle, home::EVERY, Arc::default());
}

/// Ticks [`tick_closed`] every `secs` until `stop` is set.
fn tick_every(handle: AppHandle<State>, secs: f64, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs_f64(secs));
            handle.update(|st, _| {
                tick_closed(st);
            });
        }
    });
}

/// The window's place as kept between launches.
#[derive(Serialize, Deserialize)]
struct Placed {
    position: (i32, i32),
    size: (u32, u32),
    scale: f64,
    maximized: bool,
    full_screen: bool,
}

/// Hears the window move or change size. A minimised window keeps the place it had.
pub(super) fn placed(st: &mut State, p: WindowPlacement, _: &mut Tx) -> bool {
    if !p.minimized {
        st.placed = Some(p);
    }
    false
}

/// Keeps the window's place for the next launch.
fn keep_place(st: &mut State) {
    if let Some(p) = st.placed {
        let placed = Placed {
            position: p.position,
            size: p.content_size,
            scale: p.scale,
            maximized: p.maximized,
            full_screen: p.full_screen,
        };
        let _ = crate::prefs::set(&mut st.prefs, WINDOW, &placed);
    }
}

/// The place the window was kept at, if any.
pub(super) fn kept_place(prefs: &Prefs) -> Option<WindowPlacement> {
    crate::prefs::get::<Placed>(prefs, WINDOW).map(|p| WindowPlacement {
        position: p.position,
        content_size: p.size,
        scale: p.scale,
        maximized: p.maximized,
        full_screen: p.full_screen,
        ..WindowPlacement::default()
    })
}

/// The window closed: the app keeps running, and its place is kept.
pub(super) fn closed(st: &mut State, _: &mut Tx) {
    keep_place(st);
    super::daily_speed::save(st);
    st.closed = true;
}

pub(super) fn quit(st: &mut State, _: &mut Tx) {
    crate::ended::quitting();
    keep_place(st);
    super::daily_speed::save(st);
}

pub(super) fn shown(st: &mut State, visible: bool, _: &mut Tx) {
    super::measure::visible(st, visible);
    if visible {
        st.closed = false;
    }
}

/// The Dock icon clicked: Rune shows the window again.
pub(super) fn reopened(st: &mut State, _: bool, _: &mut Tx) -> bool {
    st.closed = false;
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::*;

    /// D-943-1: the window's place saved by the old pin reads as `Placed` after the move.
    #[test]
    fn old_place_reads() {
        let prefs = crate::prefs::tests::old_prefs("place");
        let p = crate::prefs::get::<Placed>(&prefs, WINDOW).expect("the place reads");
        assert_eq!(
            (p.position, p.size, p.scale, p.maximized, p.full_screen),
            ((-1440, 25), (1200, 800), 2.0, false, true)
        );
        assert!(kept_place(&prefs).is_some());
    }

    /// D-943-1: the pills and the formatting row saved by the old pin read after the move.
    #[test]
    fn old_box_reads() {
        let prefs = crate::prefs::tests::old_prefs("mac-box");
        assert!(
            !super::super::mac_box::kept(&prefs),
            "the formatting row was hidden"
        );
        let (words, pills) = crate::prefs::get::<(String, Vec<(usize, usize, String)>)>(
            &prefs,
            "draft:role:flywheel:pills",
        )
        .expect("the pills read");
        assert_eq!(words, "@surveyor see #general and cc @design");
        assert_eq!(
            pills,
            [
                (0, 9, "surveyor".to_string()),
                (30, 37, "design".to_string())
            ]
        );
    }
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, PHONE, home_settled, kept, placeholder, press, read, runtime, until,
    };
    use rune::Key;

    fn rows(ids: &[u64]) -> Vec<(u64, String)> {
        ids.iter().map(|i| (*i, format!("t{i}"))).collect()
    }

    fn id(found: Option<&(u64, String)>) -> Option<u64> {
        found.map(|(i, _)| *i)
    }

    #[test]
    fn next_and_previous_walk_the_list_and_stop_at_its_ends() {
        let list = rows(&[10, 75, 80]);
        assert_eq!(id(walked(&list, None, 1)), Some(10), "none open: the first");
        assert_eq!(id(walked(&list, None, -1)), Some(10));
        assert_eq!(id(walked(&list, Some(10), 1)), Some(75));
        assert_eq!(id(walked(&list, Some(75), -1)), Some(10));
        assert_eq!(id(walked(&list, Some(80), 1)), None, "no wrap at the end");
        assert_eq!(id(walked(&list, Some(10), -1)), None, "nor at the start");
        assert_eq!(
            id(walked(&list, Some(5), 1)),
            None,
            "a thread not in the list"
        );
    }

    #[test]
    fn next_that_needs_you_wraps_and_skips_the_open_thread() {
        let stops = |of: &[(u64, Option<u64>)]| -> Vec<Stop> {
            let stop = |&(thread, question): &(u64, Option<u64>)| Stop {
                thread,
                question,
                title: format!("t{thread}"),
            };
            of.iter().map(stop).collect()
        };
        let to = |owed: &[Stop], open| after(owed, open).map(|s| (s.thread, s.question));
        let owed = stops(&[(2, None), (1, None), (215, None)]);
        assert_eq!(to(&owed, None), Some((2, None)));
        assert_eq!(to(&owed, Some((2, None))), Some((1, None)));
        assert_eq!(to(&owed, Some((2, Some(9)))), Some((1, None)));
        assert_eq!(to(&owed, Some((215, None))), Some((2, None)), "wraps");
        assert_eq!(to(&owed, Some((30, None))), Some((2, None)), "not owed");
        let one = stops(&[(2, None)]);
        assert_eq!(to(&one, Some((2, None))), None, "only the open one");
        assert_eq!(to(&[], None), None);

        // Two questions inside thread 7 are two stops, one after the other.
        let inside = stops(&[(2, None), (7, Some(8)), (7, Some(9))]);
        assert_eq!(to(&inside, Some((2, None))), Some((7, Some(8))));
        assert_eq!(to(&inside, Some((7, Some(8)))), Some((7, Some(9))));
        assert_eq!(to(&inside, Some((7, Some(9)))), Some((2, None)));
        assert_eq!(to(&inside, Some((7, None))), Some((7, Some(8))), "at none");
    }

    #[test]
    fn the_menu_shows_each_key_and_disables_what_cannot_run() {
        let keys: Vec<(String, Option<String>)> = items(Enabled::default())
            .iter()
            .map(|i| {
                let shortcut = i.key_equivalent_shortcut().map(|s| format!("{s:?}"));
                (i.item_id().to_owned(), shortcut)
            })
            .collect();
        for (item, shortcut) in [
            ("settings", "cmd+comma"),
            ("search", "cmd+k"),
            ("new-thread", "cmd+n"),
            ("find-in-thread", "cmd+f"),
            ("back", "cmd+bracketleft"),
            ("previous-thread", "alt+up"),
            ("next-thread", "alt+down"),
            ("next-needs-you", "alt+shift+down"),
            ("reply", "cmd+r"),
            ("larger-text", "cmd+equal"),
            ("larger-text-plus", "cmd+shift+equal"),
            ("smaller-text", "cmd+minus"),
            ("actual-size", "cmd+0"),
        ] {
            let found = keys.iter().find(|(i, _)| i == item);
            let want = format!("{:?}", key(shortcut));
            assert_eq!(
                found.and_then(|(_, k)| k.as_deref()),
                Some(want.as_str()),
                "{item}: {keys:?}"
            );
        }
        let on = |e: Enabled, item: &str| {
            items(e)
                .iter()
                .find(|i| i.item_id() == item)
                .is_some_and(|i| i.is_enabled())
        };
        let none = Enabled::default();
        assert!(on(none, "new-thread") && on(none, "next-needs-you") && on(none, "settings"));
        assert!(!on(none, "next-thread") && !on(none, "reply") && !on(none, "back"));
        assert!(!on(none, "larger-text") && !on(none, "smaller-text") && on(none, "actual-size"));
        let all = Enabled {
            walk: true,
            thread: true,
            back: true,
            larger: true,
            smaller: true,
        };
        assert!(on(all, "next-thread") && on(all, "find-in-thread") && on(all, "back"));
        assert!(on(all, "larger-text") && on(all, "larger-text-plus") && on(all, "smaller-text"));
        let plus = items(all)
            .into_iter()
            .find(|i| i.item_id() == "larger-text-plus");
        assert!(
            plus.is_some_and(|i| i.is_alternate()),
            "Command-+ stands behind Larger Text"
        );
    }

    #[test]
    fn the_dock_count_takes_each_record_that_waits_once() {
        let mut nav: Nav = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        assert_eq!(
            count(&nav),
            4,
            "nav.json: 4 need the owner, 1 of them a record to confirm"
        );
        nav.pending_answers = 2;
        assert_eq!(count(&nav), 4, "needs_you holds them already");
    }

    fn home(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn open_id(st: &State) -> Option<u64> {
        open_thread(st)
    }

    #[test]
    fn home_sets_the_dock_count_and_reads_on_while_the_window_is_closed() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        // nav.json: 4 need the owner, 1 of them a record to confirm.
        assert_eq!(read(&mut rt, |st| st.badge), Some(4));
        let started = read(&mut rt, |st| (st.closed, enabled(st)));
        let text = Enabled {
            larger: true,
            smaller: true,
            ..Enabled::default()
        };
        assert_eq!(started, (false, text), "Home holds no list");
        rt.update(|st, _| assert!(!tick_closed(st), "open, the window reads on its own"));
        rt.update(closed);
        let asked = fake.asked().len();
        rt.update(|st, _| assert!(tick_closed(st)));
        // Home is already settled, so wait for the nav read itself to be asked (t-1193).
        until(&mut rt, |_| fake.asked().len() > asked);
        let more = fake.asked()[asked..].to_vec();
        assert!(
            !more.is_empty() && more.iter().all(|u| u.ends_with("/api/nav")),
            "{more:?}"
        );
        rt.update(|st, tx| shown(st, true, tx));
        rt.update(|st, _| assert!(!tick_closed(st)));
    }

    #[test]
    fn the_scheduled_read_while_closed_shows_a_changed_count_from_the_nav_alone() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        assert_eq!(platform::badges().last(), Some(&4), "Home set the count");
        rt.update(closed);
        // The nav now says 2 need the owner, no record among them.
        let nav = crate::fixtures::nav::NAV
            .replacen("\"needs_you\": 4", "\"needs_you\": 2", 1)
            .replacen("\"pending_answers\": 1", "\"pending_answers\": 0", 1);
        assert_ne!(nav, crate::fixtures::nav::NAV);
        fake.serve("/api/nav", nav);
        let asked = fake.asked().len();
        let stop = Arc::new(AtomicBool::new(false));
        let (handle, every) = (read(&mut rt, |st| st.handle.clone().unwrap()), stop.clone());
        tick_every(handle, 0.05, every);
        until(&mut rt, |st| st.badge == Some(2));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            platform::badges().last(),
            Some(&2),
            "the Dock icon was given it"
        );
        let more = fake.asked()[asked..].to_vec();
        assert!(!more.is_empty(), "the worker read");
        assert!(
            more.iter().all(|u| u.ends_with("/api/nav")),
            "nav alone: {more:?}"
        );
    }

    #[test]
    fn next_and_previous_walk_a_channel_and_next_needs_you_walks_needs_you() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        rt.update(|st, _| {
            channel::open(
                st,
                Place::Channel(Channel::Work("identities".into()), "identities".into()),
            )
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if !matches!(c.read, channel::Read::Loading)),
        );
        assert!(read(&mut rt, |st| enabled(st).walk));
        let ids = read(&mut rt, |st| {
            list(st)
                .unwrap()
                .iter()
                .map(|(i, _)| *i)
                .collect::<Vec<_>>()
        });
        assert!(ids.len() >= 2, "{ids:?}");
        rt.update(|st, _| walk(st, 1));
        assert_eq!(read(&mut rt, open_id), Some(ids[0]), "none open: the first");
        rt.update(|st, _| walk(st, 1));
        assert_eq!(read(&mut rt, open_id), Some(ids[1]));
        assert_eq!(
            read(&mut rt, |st| st.depth()),
            3,
            "in place of the last thread"
        );
        rt.update(|st, _| walk(st, -1));
        rt.update(|st, _| walk(st, -1));
        assert_eq!(read(&mut rt, open_id), Some(ids[0]), "no wrap");
        let on = read(&mut rt, enabled);
        assert!(on.walk && on.thread && on.back);

        rt.update(next_needing);
        assert_eq!(read(&mut rt, open_id), Some(2));
        rt.update(next_needing);
        assert_eq!(read(&mut rt, open_id), Some(1));
        rt.update(next_needing);
        rt.update(next_needing);
        assert_eq!(read(&mut rt, open_id), Some(2), "wraps at the end");
    }

    #[test]
    fn recent_walks_in_activity_order_and_new_thread_opens_general() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        rt.update(|st, _| super::super::recent::open(st));
        until(&mut rt, |st| list(st).is_some_and(|rows| rows.len() == 4));
        assert!(read(&mut rt, |st| enabled(st).walk));
        rt.update(|st, _| walk(st, 1));
        assert_eq!(read(&mut rt, open_id), Some(14));
        rt.update(|st, _| walk(st, 1));
        assert_eq!(read(&mut rt, open_id), Some(13));
        rt.update(|st, _| walk(st, -1));
        assert_eq!(read(&mut rt, open_id), Some(14));
        rt.update(new_thread);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            placeholder(&rt, "compose-text").as_deref(),
            Some("New thread")
        );
        assert!(
            matches!(rt.state.top(), Screen::Channel(c) if matches!(c.place, Place::Channel(Channel::General, _)))
        );
    }

    #[test]
    fn with_nothing_owed_next_needs_you_stays_and_says_so() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/needs-you", r#"{"topics":[]}"#);
        let mut rt = home(&fake);
        rt.update(next_needing);
        rt.frame(1.0 / 60.0);
        assert_eq!(read(&mut rt, open_id), None);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Nothing needs you"),
            "VoiceOver hears it"
        );
    }

    #[test]
    fn new_thread_keeps_direct_with_about_open() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), crate::ui_tests::MAC);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| channel::open(st, Place::Role("flywheel".into())));
        rt.update(|st, _| super::super::sheet::open(st, "flywheel"));
        rt.update(new_thread);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(read(&mut rt, |st| {
            st.nav.entries().iter().any(|id| matches!(st.screen(*id), Screen::Channel(c) if c.place == Place::Role("flywheel".into())))
        }));
        let focused = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(focused.is_some_and(|p| p.contains("compose-text")));
        for c in "look".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(_, url, _)| url.ends_with("/api/topics"))
        });
        let sent: serde_json::Value = fake
            .written()
            .into_iter()
            .find(|(_, url, _)| url.ends_with("/api/topics"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .unwrap();
        assert_eq!(sent["to"], "flywheel");
    }

    #[test]
    fn new_thread_on_home_opens_general_with_its_box_focused() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        rt.update(new_thread);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let general = read(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Channel(Channel::General, "General".into())),
        );
        assert!(general);
        let focused = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(focused.is_some_and(|p| p.contains("compose-text")));
    }

    #[test]
    fn the_box_new_thread_opens_from_home_reads_new_thread_and_sends_to_general() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        rt.update(new_thread);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            placeholder(&rt, "compose-text").as_deref(),
            Some("New thread")
        );
        for c in "look".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if !c.sending),
        );
        let sent: Vec<serde_json::Value> = fake
            .written()
            .into_iter()
            .filter(|(m, url, _)| *m == Method::Json && url == &format!("{KEPT}/api/topics"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect();
        assert_eq!(
            sent,
            [serde_json::json!({
                "text": "look",
                "work": null, "to": null, "tags": [], "files": [],
            })]
        );
    }

    #[test]
    fn the_window_place_is_kept_on_close_but_not_while_minimised() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        let place = WindowPlacement {
            position: (40, 60),
            content_size: (1200, 800),
            scale: 2.0,
            ..WindowPlacement::default()
        };
        rt.update(move |st, tx| {
            placed(st, place, tx);
            let small = WindowPlacement {
                minimized: true,
                ..WindowPlacement::default()
            };
            placed(st, small, tx);
            closed(st, tx);
        });
        let back = read(&mut rt, |st| kept_place(&st.prefs)).expect("kept");
        assert_eq!(
            (back.position, back.content_size, back.scale),
            ((40, 60), (1200, 800), 2.0)
        );
        assert!(read(&mut rt, |st| st.closed));
    }
}
