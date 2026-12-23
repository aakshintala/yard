//! Search's "Channels and roles" group (app.md, Search in the app; console-api.md, Search): the
//! channels and roles whose names hold the words, matched against the nav Home read, so they show
//! as the owner types and with no read of the console.

use std::cmp::Reverse;

use rune::{El, col, el, text};
use rune_kit::Kit;

use super::{SHORTEST, Search, find, small};
use crate::client::nav::{Mark, Nav};
use crate::client::topics;
use crate::ui::{Fit as _, State, channel, home, links, mark, thread};

/// The Kind chip's value for the group alone: the console is not searched.
pub(super) const KIND: &str = "place";
/// The key of the row that shows every match.
const ALL: &str = "named-all";
/// The matches shown before that row.
const FIRST: usize = 5;

/// A channel or a role whose name holds the words.
#[derive(Clone, PartialEq)]
pub struct Named {
    pub(super) place: channel::Place,
    name: String,
    face: Face,
    hidden: bool,
}

/// What stands before the name, as on Home.
#[derive(Clone, PartialEq)]
enum Face {
    Sign(&'static str),
    /// A role's mark, and its picture's hash.
    Mark(Option<Mark>, Option<String>),
}

impl Named {
    pub(super) fn key(&self) -> String {
        match &self.place {
            channel::Place::Channel(topics::Channel::General, _) => "named-general".into(),
            channel::Place::Channel(topics::Channel::Work(slug), _) => {
                format!("named-channel-{slug}")
            }
            channel::Place::Role(role) => format!("named-role-{role}"),
        }
    }
}

/// `s` as names are compared: in lowercase, with no accents.
fn plain(s: &str) -> String {
    let mut parts = String::new();
    rune_unicode::decompose_nfd(&s.to_lowercase(), &mut parts);
    let mut out = String::with_capacity(parts.len());
    for c in parts.chars() {
        match c {
            // The combining marks an accented letter comes apart into.
            '\u{300}'..='\u{36f}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe20}'..='\u{fe2f}' => {}
            // Letters that do not come apart.
            'ł' => out.push('l'),
            'ø' => out.push('o'),
            'đ' | 'ð' => out.push('d'),
            'ħ' => out.push('h'),
            'ŧ' => out.push('t'),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            _ => out.push(c),
        }
    }
    out
}

/// The places `nav` holds that `typed` finds: every word of it starts a word of one of the
/// place's names. A name that is `typed` comes first, then the rest by latest activity.
fn matches(nav: &Nav, typed: &str) -> Vec<Named> {
    let whole = plain(typed);
    let words = thread::words(&whole);
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(bool, Option<i64>, Named)> = Vec::new();
    let mut add = |names: &[&str], last_at: Option<i64>, named: Named| {
        let names: Vec<String> = names.iter().map(|n| plain(n)).collect();
        let holds = names.iter().any(|name| {
            let held = thread::words(name);
            words.iter().all(|w| held.iter().any(|h| h.starts_with(w)))
        });
        if holds {
            found.push((names.contains(&whole), last_at, named));
        }
    };
    add(
        &["General"],
        nav.general.last_at,
        Named {
            place: channel::Place::Channel(topics::Channel::General, "General".into()),
            name: "General".into(),
            face: Face::Sign("#"),
            hidden: false,
        },
    );
    for w in &nav.works {
        add(
            &[&w.name, &w.slug],
            w.last_at,
            Named {
                place: channel::Place::Channel(
                    topics::Channel::Work(w.slug.clone()),
                    w.name.clone(),
                ),
                name: w.name.clone(),
                face: Face::Sign(home::sign(&w.kind)),
                hidden: w.hidden,
            },
        );
    }
    let display = nav.display_names();
    for role in Search::roles(nav) {
        let name = display
            .get(role)
            .cloned()
            .unwrap_or_else(|| home::id_name(role));
        let last_at = nav
            .direct
            .iter()
            .find(|d| d.role == role)
            .and_then(|d| d.last_at);
        add(
            &[&name, role],
            last_at,
            Named {
                place: channel::Place::Role(role.to_owned()),
                name: name.clone(),
                face: Face::Mark(
                    nav.mark(role).cloned(),
                    nav.picture(role).map(str::to_owned),
                ),
                hidden: false,
            },
        );
    }
    // Stable: a tie keeps the nav's order.
    found.sort_by_key(|(exact, last_at, _)| (!exact, Reverse(*last_at)));
    found.into_iter().map(|(.., named)| named).collect()
}

/// Matches the names again, each frame: the words change as they are typed, and the nav lands
/// and changes under the screen. Returns whether the matches changed.
pub(super) fn refresh(st: &mut State) -> bool {
    let Some(typed) = find(st).map(|s| s.edit.text.trim().to_owned()) else {
        return false;
    };
    let found = home::nav_now(st)
        .filter(|_| typed.len() >= SHORTEST)
        .map(|nav| matches(nav, &typed));
    let Some(s) = find(st).filter(|s| s.found != found) else {
        return false;
    };
    s.keeping(|s| s.found = found);
    true
}

impl Search {
    /// Every match, when the chips let the group show; `None` when they do not, and before
    /// Home's read is in. In, set by the screen Search was opened from, does not hide it until
    /// the owner has made a choice in In or From.
    pub(super) fn named(&self) -> Option<&[Named]> {
        let shows = match self.kind.as_ref().map(|(v, _)| v.as_str()) {
            Some(KIND) => true,
            None => !self.chose_scope || (self.place.is_none() && self.from.is_none()),
            Some(_) => false,
        };
        self.found.as_deref().filter(|_| shows)
    }

    /// The group's rows, and the count "Show all" names when there are more than they are.
    pub(super) fn group(&self) -> (&[Named], Option<usize>) {
        let all = self.named().unwrap_or_default();
        if all.len() > FIRST && !self.all_named && !self.places_alone() {
            (&all[..FIRST], Some(all.len()))
        } else {
            (all, None)
        }
    }

    /// The keys of the group's rows as Up and Down walk them.
    pub(super) fn group_keys(&self) -> Vec<String> {
        let (named, more) = self.group();
        let mut out: Vec<String> = named.iter().map(Named::key).collect();
        out.extend(more.map(|_| ALL.to_owned()));
        out
    }
}

/// Opens a channel, or the conversation with a role. A hidden channel stays hidden.
pub(super) fn open(st: &mut State, place: channel::Place) {
    links::open_place(st, place);
}

/// "Show all": the rest of the matches, where they are.
pub(super) fn show_all(st: &mut State) {
    if let Some(s) = find(st) {
        s.keeping(|s| s.all_named = true);
    }
}

fn row(named: &Named, selected: bool, k: &Kit) -> El {
    let label = match named.hidden {
        true => format!("{}, Hidden", named.name),
        false => named.name.clone(),
    };
    let face = match (&named.face, &named.place) {
        (Face::Mark(held, picture), channel::Place::Role(role)) => {
            mark::view(held.as_ref(), picture.as_deref(), role, 22.0, false, k)
        }
        (Face::Sign(sign), _) => text(*sign)
            .font(k.ty.ui)
            .color(k.c.text_faint)
            .w(k.text_size(22.0))
            .a11y_hidden(),
        (Face::Mark(..), _) => el(),
    };
    let place = named.place.clone();
    let mut out = home::press_row(named.key(), label, move |st| open(st, place.clone()))
        .focusable(true)
        .child(face)
        .child(
            text(named.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0)
                .fit(k),
        );
    if named.hidden {
        out = out.child(small("Hidden".into(), k));
    }
    if selected {
        out = out.fill(k.c.bg_deep);
    }
    out
}

/// The group under its heading, when it has a row.
pub(super) fn view(s: &Search, k: &Kit) -> Option<El> {
    let (named, more) = s.group();
    if named.is_empty() {
        return None;
    }
    let mut out = col()
        .w_full()
        .child(home::heading("Channels and roles", k).key("search-named-head"));
    for (i, n) in named.iter().enumerate() {
        out = out.child(row(n, s.sel == Some(i), k));
    }
    if let Some(total) = more {
        let words = format!("Show all {total}");
        let mut all = home::press_row(ALL.into(), words.clone(), show_all)
            .focusable(true)
            .child(
                text(words)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .fit(k),
            );
        if s.sel == Some(named.len()) {
            all = all.fill(k.c.bg_deep);
        }
        out = out.child(all);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::super::tests::{cmd, home as at_home, open, search, searches, typed, until};
    use super::super::{QUIET, shown};
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::Screen;
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, compare, has, kept, press, read, rect, runtime, tap, texts,
    };

    /// The fixture's nav with `change` made to it.
    fn changed(change: impl FnOnce(&mut Value)) -> Value {
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        change(&mut nav);
        nav
    }

    /// The keys of the places `typed` finds in the fixture's nav with `change` made to it.
    fn finds(change: impl FnOnce(&mut Value), typed: &str) -> Vec<String> {
        let nav: Nav = serde_json::from_value(changed(change)).unwrap();
        matches(&nav, typed).iter().map(Named::key).collect()
    }

    /// Seven channels, "Run 1" to "Run 7", each later than the one before.
    fn runs(fake: &Fake) {
        let nav = changed(|nav| {
            let one = nav["works"][0].clone();
            for n in 1..=7 {
                let mut work = one.clone();
                work["slug"] = json!(format!("run-{n}"));
                work["name"] = json!(format!("Run {n}"));
                work["last_at"] = json!(1_796_000_000_000_i64 + n);
                nav["works"].as_array_mut().unwrap().push(work);
            }
        });
        fake.serve("/api/nav", nav.to_string());
    }

    /// The keys of the group's rows, in order, when they are all drawn.
    fn rows(rt: &mut Runtime<State>) -> Vec<String> {
        let keys = read(rt, |st| shown(st).unwrap().group_keys());
        for key in &keys {
            assert!(has(rt, key), "{key} is drawn");
        }
        keys
    }

    fn says(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    /// The channel or role's page on top.
    fn on_top(rt: &mut Runtime<State>) -> Option<channel::Place> {
        read(rt, |st| match st.top() {
            Screen::Channel(c) => Some(c.place.clone()),
            _ => None,
        })
    }

    fn eval() -> channel::Place {
        channel::Place::Channel(topics::Channel::Work("eval".into()), "Eval".into())
    }

    fn surveyor() -> channel::Place {
        channel::Place::Role("surveyor".into())
    }

    fn frames(rt: &mut Runtime<State>) {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// Home at `size` with Search opened over it.
    fn searching(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = at_home(fake, size);
        if size == PHONE {
            open(&mut rt, "bar-search");
        } else {
            open(&mut rt, "side-search");
        }
        rt
    }

    fn pick(rt: &mut Runtime<State>, chip: &str, n: usize) {
        tap(rt, &format!("chip-{chip}"));
        rt.frame(1.0 / 60.0);
        tap(rt, &format!("pick-{chip}-{n}"));
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn a_channel_is_found_by_name_and_by_slug() {
        let renamed = |nav: &mut Value| nav["works"][0]["name"] = json!("Scoring");
        assert_eq!(finds(renamed, "scor"), ["named-channel-eval"]);
        assert_eq!(finds(renamed, "eval"), ["named-channel-eval"]);
        assert_eq!(
            finds(|_| {}, "fiber-cut"),
            ["named-channel-fiber-cutover"]
        );
        let purpose = |nav: &mut Value| nav["works"][0]["purpose"] = json!("Zebras");
        assert!(finds(purpose, "zebra").is_empty(), "no purpose is searched");
    }

    #[test]
    fn a_role_is_found_by_display_name_and_by_id() {
        let named = |nav: &mut Value| nav["roles"]["surveyor"]["name"] = json!("Scout");
        assert_eq!(finds(named, "sco"), ["named-role-surveyor"]);
        assert_eq!(finds(named, "surv"), ["named-role-surveyor"]);
        assert!(
            finds(named, "scout surveyor").is_empty(),
            "every word is of one name"
        );
    }

    #[test]
    fn general_and_a_word_in_the_middle_of_a_name_are_found() {
        assert_eq!(finds(|_| {}, "gene"), ["named-general"]);
        assert_eq!(finds(|_| {}, "cut"), ["named-channel-fiber-cutover"]);
        assert_eq!(finds(|_| {}, "cut fib"), ["named-channel-fiber-cutover"]);
        assert!(finds(|_| {}, "over").is_empty(), "not the middle of a word");
        assert!(finds(|_| {}, "cut zz").is_empty(), "every word");
        assert!(finds(|_| {}, "--").is_empty(), "no word at all");
    }

    #[test]
    fn case_and_accents_are_ignored() {
        let accented = |nav: &mut Value| nav["works"][0]["name"] = json!("Évaluation Łódź");
        for typed in ["EVALU", "lodz", "Łód", "éval"] {
            assert_eq!(finds(accented, typed), ["named-channel-eval"], "{typed}");
        }
        assert_eq!(finds(|_| {}, "idéntî"), ["named-channel-identities"]);
    }

    #[test]
    fn the_name_that_is_the_query_comes_first_then_the_latest_activity() {
        // Flaky tests has a last post; Flywheel's page has none.
        assert_eq!(
            finds(|_| {}, "fl"),
            ["named-channel-flaky-tests", "named-role-flywheel"]
        );
        // Identities is later than Eval, and yet "eval" is Eval's name.
        let longer = |nav: &mut Value| nav["works"][1]["name"] = json!("Eval results");
        assert_eq!(
            finds(longer, "eva"),
            ["named-channel-identities", "named-channel-eval"]
        );
        assert_eq!(
            finds(longer, "Eval"),
            ["named-channel-eval", "named-channel-identities"]
        );
    }

    #[test]
    fn the_group_shows_above_the_results_before_the_console_answers() {
        let fake = Arc::new(Fake::console());
        let mut rt = searching(&fake, PHONE);
        typed(&mut rt, "e");
        rt.frame(1.0 / 60.0);
        assert!(rows(&mut rt).is_empty(), "one byte finds nothing");
        typed(&mut rt, "v");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!(searches(&fake).is_empty(), "the console is not asked yet");
        assert_eq!(rows(&mut rt), ["named-channel-eval"]);
        assert!(says(&rt, "Channels and roles"));
        rt.frame(QUIET);
        until(&mut rt, super::super::settled);
        assert!(rect(&rt, "named-channel-eval")[1] < rect(&rt, "result-30")[1]);
        assert!(has(&rt, "search-named-rule"));
    }

    #[test]
    fn a_hidden_channel_is_found_says_so_and_stays_hidden() {
        let fake = Arc::new(Fake::console());
        let nav = changed(|nav| nav["works"][0]["hidden"] = json!(true));
        fake.serve("/api/nav", nav.to_string());
        let mut rt = searching(&fake, PHONE);
        search(&mut rt, "eval");
        assert_eq!(rows(&mut rt), ["named-channel-eval"]);
        assert!(says(&rt, "Hidden"));
        tap(&mut rt, "named-channel-eval");
        frames(&mut rt);
        assert_eq!(on_top(&mut rt), Some(eval()));
        assert!(read(&mut rt, |st| home::nav_now(st).unwrap().works[0].hidden));
    }

    #[test]
    fn show_all_follows_five_matches() {
        let fake = Arc::new(Fake::console());
        runs(&fake);
        let mut rt = searching(&fake, PHONE);
        search(&mut rt, "run");
        let five: Vec<String> = (3..=7)
            .rev()
            .map(|n| format!("named-channel-run-{n}"))
            .collect();
        assert_eq!(rows(&mut rt), [five, vec!["named-all".into()]].concat());
        assert!(says(&rt, "Show all 7"));
        tap(&mut rt, "named-all");
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&mut rt).len(), 7);
        assert!(!has(&rt, "named-all"));
    }

    #[test]
    fn a_press_opens_the_channel_and_the_roles_conversation() {
        let fake = Arc::new(Fake::console());
        for size in [PHONE, WIDE] {
            for (words, key, place) in [
                ("eval", "named-channel-eval", eval()),
                ("surveyor", "named-role-surveyor", surveyor()),
            ] {
                let mut rt = searching(&fake, size);
                search(&mut rt, words);
                tap(&mut rt, key);
                frames(&mut rt);
                assert_eq!(on_top(&mut rt), Some(place), "{words} at {size:?}");
            }
        }
    }

    #[test]
    fn on_the_mac_down_and_return_open_them_and_down_goes_on_into_the_results() {
        let fake = Arc::new(Fake::console());
        for (words, place) in [("eval", eval()), ("surveyor", surveyor())] {
            let mut rt = searching(&fake, WIDE);
            search(&mut rt, words);
            press(&mut rt, Key::Down);
            press(&mut rt, Key::Enter);
            frames(&mut rt);
            assert_eq!(on_top(&mut rt), Some(place), "{words}");
        }
        let mut rt = searching(&fake, WIDE);
        typed(&mut rt, "eval");
        rt.frame(1.0 / 60.0);
        // On the group's row before the console has answered, and on it still after.
        press(&mut rt, Key::Down);
        rt.frame(QUIET);
        until(&mut rt, super::super::settled);
        let sel = |rt: &mut Runtime<State>| read(rt, |st| shown(st).unwrap().sel);
        assert_eq!(sel(&mut rt), Some(0));
        press(&mut rt, Key::Down);
        assert_eq!(sel(&mut rt), Some(1), "the first result follows the group");
        press(&mut rt, Key::Enter);
        frames(&mut rt);
        assert!(
            read(&mut rt, |st| st
                .open()
                .any(|s| matches!(s, Screen::Thread(_)))),
            "Return on it opens the thread"
        );
    }

    #[test]
    fn the_selection_stays_on_its_result_when_a_choice_takes_the_group_away() {
        let fake = Arc::new(Fake::console());
        let mut rt = searching(&fake, WIDE);
        search(&mut rt, "eval");
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Down);
        // In starts set to General, so Any in From changes no query.
        pick(&mut rt, "from", 0);
        assert!(rows(&mut rt).is_empty());
        assert_eq!(read(&mut rt, |st| shown(st).unwrap().sel), Some(0));
    }

    #[test]
    fn on_the_mac_return_on_show_all_shows_the_rest_and_stands_on_the_sixth() {
        let fake = Arc::new(Fake::console());
        runs(&fake);
        let mut rt = searching(&fake, WIDE);
        search(&mut rt, "run");
        for _ in 0..6 {
            press(&mut rt, Key::Down);
        }
        press(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&mut rt).len(), 7);
        press(&mut rt, Key::Enter);
        frames(&mut rt);
        assert_eq!(
            on_top(&mut rt),
            Some(channel::Place::Channel(
                topics::Channel::Work("run-2".into()),
                "Run 2".into()
            ))
        );
    }

    /// Search opened with Command-K from the page `from` opens, where In starts set.
    fn from_page(fake: &Arc<Fake>, from: &str) -> Runtime<State> {
        let mut rt = at_home(fake, WIDE);
        tap(&mut rt, from);
        frames(&mut rt);
        cmd(&mut rt, Key::Text("k".into()));
        assert!(
            read(&mut rt, |st| shown(st).unwrap().place.is_some()),
            "In starts set from {from}"
        );
        rt
    }

    const PAGES: [&str; 2] = ["channel-identities", "role-surveyor"];

    #[test]
    fn in_set_by_default_leaves_the_group_until_the_owner_chooses_in_or_from() {
        let fake = Arc::new(Fake::console());
        for from in PAGES {
            let mut rt = from_page(&fake, from);
            search(&mut rt, "flaky");
            let flaky = ["named-channel-flaky-tests"];
            assert_eq!(rows(&mut rt), flaky, "{from}: In set by default");
            tap(&mut rt, "chip-in");
            rt.frame(1.0 / 60.0);
            press(&mut rt, Key::Escape);
            assert!(!has(&rt, "pick-in-0"), "the menu closed");
            assert_eq!(rows(&mut rt), flaky, "{from}: nothing was chosen");

            pick(&mut rt, "from", 1);
            assert!(rows(&mut rt).is_empty(), "{from}: From set");
            tap(&mut rt, "chip-from-clear");
            rt.frame(1.0 / 60.0);
            assert!(rows(&mut rt).is_empty(), "{from}: In is still set");
            tap(&mut rt, "chip-in-clear");
            rt.frame(1.0 / 60.0);
            assert_eq!(rows(&mut rt), flaky, "{from}: In cleared");

            pick(&mut rt, "in", 1);
            assert!(rows(&mut rt).is_empty(), "{from}: In set by the owner");
        }
    }

    #[test]
    fn the_group_shows_with_kind_any_or_channels_and_roles() {
        for from in PAGES {
            let fake = Arc::new(Fake::console());
            runs(&fake);
            let mut rt = from_page(&fake, from);
            search(&mut rt, "run");
            assert_eq!(rows(&mut rt).len(), 6, "{from}: Any");
            for kind in [1, 2, 3] {
                pick(&mut rt, "kind", kind);
                assert!(rows(&mut rt).is_empty(), "{from}: Kind {kind}");
            }
            let asked = searches(&fake).len();
            let set = read(&mut rt, |st| shown(st).unwrap().place.clone());
            pick(&mut rt, "kind", 4);
            rt.frame(QUIET);
            rt.frame(1.0 / 60.0);
            assert_eq!(rows(&mut rt).len(), 7, "{from}: every match");
            assert!(says(&rt, "Kind: Channels and roles"));
            assert!(!has(&rt, "chip-in") && !has(&rt, "chip-from"), "{from}");
            assert!(!has(&rt, "result-30") && !has(&rt, "search-loading"));
            assert_eq!(searches(&fake).len(), asked, "no search is sent");
            pick(&mut rt, "kind", 0);
            assert!(has(&rt, "chip-from"));
            assert_eq!(read(&mut rt, |st| shown(st).unwrap().place.clone()), set);
            assert_eq!(rows(&mut rt).len(), 6, "{from}: Any again");
        }
    }

    #[test]
    fn with_channels_and_roles_alone_nothing_is_asked_and_nothing_found_says_so() {
        let fake = Arc::new(Fake::console());
        let mut rt = searching(&fake, PHONE);
        pick(&mut rt, "kind", 4);
        assert!(!says(&rt, "Nothing matches"), "nothing is typed");
        tap(&mut rt, "search-field");
        typed(&mut rt, "zz");
        rt.frame(QUIET);
        rt.frame(1.0 / 60.0);
        assert!(says(&rt, "Nothing matches") && says(&rt, "Kind: Channels and roles"));
        assert!(searches(&fake).is_empty());
    }

    #[test]
    fn before_homes_read_is_in_the_group_is_absent() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::open(st));
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "search-field");
        search(&mut rt, "eval");
        assert!(read(&mut rt, |st| home::nav_now(st).is_none()));
        assert!(rows(&mut rt).is_empty() && !says(&rt, "Channels and roles"));
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::nav_now(st).is_some());
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&mut rt), ["named-channel-eval"]);
    }

    #[test]
    fn when_the_consoles_search_fails_the_group_stands_above_the_error() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/search?q=eval", "{");
        let mut rt = searching(&fake, PHONE);
        search(&mut rt, "eval");
        assert_eq!(rows(&mut rt), ["named-channel-eval"]);
        assert!(rect(&rt, "named-channel-eval")[1] < rect(&rt, "search-error")[1]);
    }

    #[test]
    fn nothing_matches_shows_only_when_the_group_is_empty_too() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/search?q=eval", r#"{"results":[],"next_before":null}"#);
        let mut rt = searching(&fake, PHONE);
        search(&mut rt, "eval");
        assert_eq!(rows(&mut rt), ["named-channel-eval"]);
        assert!(!says(&rt, "Nothing matches"));

        fake.serve("/api/search?q=zzz", r#"{"results":[],"next_before":null}"#);
        let mut rt = searching(&fake, PHONE);
        search(&mut rt, "zzz");
        assert!(rows(&mut rt).is_empty() && says(&rt, "Nothing matches"));
    }

    #[test]
    fn the_group_is_drawn_above_the_results() {
        let fake = Arc::new(Fake::console());
        for (size, name) in [(PHONE, "search-named-390"), (WIDE, "search-named-1200")] {
            let nav = changed(|nav| nav["works"][4]["hidden"] = json!(true));
            fake.serve("/api/nav", nav.to_string());
            let mut rt = searching(&fake, size);
            search(&mut rt, "fl");
            compare(&mut rt, name);
        }
        let mut rt = searching(&fake, PHONE);
        pick(&mut rt, "kind", 4);
        tap(&mut rt, "search-field");
        typed(&mut rt, "fl");
        rt.frame(QUIET);
        rt.frame(1.0 / 60.0);
        compare(&mut rt, "search-named-only-390");
    }
}
