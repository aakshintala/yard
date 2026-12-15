use std::sync::Arc;

use rune::Runtime;

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, read, runtime, texts, until};

/// The width the ticket's rendered tests name for the Mac.
const WIDEST: (f32, f32) = (1280.0, 800.0);

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Home, then the list opened as a place and read.
fn listed(size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, size);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    rt.click(key);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The ids of the rows drawn, in order.
fn rows(rt: &Runtime<State>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .filter_map(|k| k.strip_prefix("tickets-row-").map(str::to_owned))
        .collect()
}

fn on_top<T: 'static>(rt: &mut Runtime<State>, f: impl FnOnce(&Tickets) -> T) -> Option<T> {
    read(rt, |st| top(st).map(f))
}

/// Picks entry `n` of the open menu `name`, a menu item from 900 points or a sheet's row.
fn pick(rt: &mut Runtime<State>, pill: &str, name: &str, n: usize) {
    click(rt, pill);
    click(rt, &format!("pick-{name}-{n}"));
}

#[test]
fn the_list_draws_at_390_and_1280() {
    let mut rt = listed(PHONE);
    compare(&mut rt, "tickets-phone");
    let mut rt = listed(WIDEST);
    compare(&mut rt, "tickets-wide");
}

#[test]
fn the_tabs_count_the_tickets_each_holds() {
    let mut rt = listed(WIDEST);
    // Open holds ready, running, parked, blocked and held: 4 + 2 + 3 + 1 + 1.
    let shown = texts(&rt);
    for (tab, name, n) in [("open", "Open", "11"), ("running", "Running", "4"), ("parked", "Parked", "2"), ("done", "Done", "6")] {
        assert!(has(&rt, &format!("tickets-tab-{tab}")));
        let at = shown.iter().position(|t| t == name).unwrap_or_else(|| panic!("{name}: {shown:?}"));
        assert_eq!(shown[at + 1], n, "{name}");
    }
    assert_eq!(rows(&rt).len(), 11);
    click(&mut rt, "tickets-tab-parked");
    let mut parked = rows(&rt);
    parked.sort();
    assert_eq!(parked, ["t-38", "t-49"]);
    click(&mut rt, "tickets-tab-done");
    assert_eq!(rows(&rt), ["t-42", "t-40", "t-39", "t-36", "t-35", "t-33"]);
}

#[test]
fn the_text_filter_keeps_the_rows_whose_title_or_id_holds_it() {
    let mut rt = listed(WIDEST);
    rt.update(|st, _| {
        if let Screen::Tickets(t) = st.top_mut() {
            t.edit.text = "RENAMED".into();
        }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-49"]);
    rt.update(|st, _| {
        if let Screen::Tickets(t) = st.top_mut() {
            t.edit.text = "t-36".into();
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(rows(&rt).is_empty());
    click(&mut rt, "tickets-tab-done");
    assert_eq!(rows(&rt), ["t-36"]);
    rt.update(|st, _| {
        if let Screen::Tickets(t) = st.top_mut() {
            t.edit.text = "nothing like it".into();
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tickets-none"));
}

#[test]
fn the_menus_set_each_filter_on_the_mac() {
    let mut rt = listed(WIDEST);
    for pill in ["tickets-state", "tickets-labels", "tickets-milestone", "tickets-kind", "tickets-repo", "tickets-sort"] {
        assert!(has(&rt, pill), "{pill}");
    }
    assert!(!has(&rt, "tickets-filters"));
    // Kind: All kinds, Task, Bug.
    pick(&mut rt, "tickets-kind", "kind", 2);
    assert_eq!(rows(&rt), ["t-38"]);
    pick(&mut rt, "tickets-kind", "kind", 0);
    // Repo: All repos, fiber, yard.
    pick(&mut rt, "tickets-repo", "repo", 2);
    assert!(rows(&rt).iter().all(|id| ["t-44", "t-52", "t-38", "t-56"].contains(&id.as_str())), "{:?}", rows(&rt));
    pick(&mut rt, "tickets-repo", "repo", 0);
    // Milestone: All milestones, then by rank and name, then No milestone.
    let ms = on_top(&mut rt, |t| milestones(t.list())).unwrap();
    let v05 = ms.iter().position(|m| m == "v0.5").unwrap() + 1;
    pick(&mut rt, "tickets-milestone", "milestone", v05);
    let mut open = rows(&rt);
    open.sort();
    assert_eq!(open, ["t-55", "t-57"]);
    pick(&mut rt, "tickets-milestone", "milestone", 0);
    // State: All states, Running, Parked, Ready, Blocked, Held, Done.
    pick(&mut rt, "tickets-state", "state", 5);
    assert_eq!(rows(&rt), ["t-57"]);
    assert!(has(&rt, "tickets-doing-t-57"));
    pick(&mut rt, "tickets-state", "state", 4);
    assert_eq!(rows(&rt), ["t-51"]);
    pick(&mut rt, "tickets-state", "state", 0);
    // Labels: All labels, then each label.
    let labels = on_top(&mut rt, |t| sorted_set(t.list().iter().flat_map(|x| x.labels.iter().map(String::as_str)))).unwrap();
    let improve = labels.iter().position(|l| l == "improve").unwrap() + 1;
    pick(&mut rt, "tickets-labels", "labels", improve);
    assert_eq!(rows(&rt), ["t-44"]);
    pick(&mut rt, "tickets-labels", "labels", 0);
    // Sort: Oldest first puts the lowest number first.
    pick(&mut rt, "tickets-sort", "sort", 1);
    let shown = rows(&rt);
    let numbers: Vec<u32> = shown.iter().map(|id| id[2..].parse().unwrap()).collect();
    assert!(numbers.windows(2).all(|w| w[0] < w[1]), "{shown:?}");
}

#[test]
fn by_milestone_groups_the_rows_and_a_group_folds() {
    let mut rt = listed(WIDEST);
    pick(&mut rt, "tickets-sort", "sort", 4);
    for group in ["Lanes", "v0.4", "v0.5", "No milestone"] {
        assert!(has(&rt, &format!("tickets-group-{group}")), "{group}: {:?}", texts(&rt));
    }
    // The first two groups with open tickets start open; the rest start folded.
    assert!(has(&rt, "tickets-row-t-44"));
    let started = has(&rt, "tickets-row-t-55");
    click(&mut rt, "tickets-group-v0.5");
    assert_eq!(has(&rt, "tickets-row-t-55"), !started);
    click(&mut rt, "tickets-group-v0.5");
    assert_eq!(has(&rt, "tickets-row-t-55"), started);
}

#[test]
fn the_menus_fold_into_filters_under_920_and_the_tabs_under_760() {
    // The main column at 1100 points is 800: the four menus fold, the tabs stay.
    let mut rt = listed(MAC);
    assert!(has(&rt, "tickets-filters") && has(&rt, "tickets-state") && has(&rt, "tickets-sort"));
    assert!(!has(&rt, "tickets-labels") && !has(&rt, "tickets-kind"));
    assert!(has(&rt, "tickets-tab-open") && has(&rt, "tickets-filter"));
    // The Filters menu sets a Kind.
    click(&mut rt, "tickets-filters");
    let bug = read(&mut rt, |st| {
        let t = top(st)?;
        entries(t, Pick::Filters).iter().position(|e| matches!(e, Entry::Choice { label, .. } if label == "Bug"))
    });
    click(&mut rt, &format!("pick-filters-{}", bug.expect("a Bug choice")));
    assert_eq!(rows(&rt), ["t-38"]);

    // On the phone the tabs are one menu and the filter a search button.
    let mut rt = listed(PHONE);
    assert!(has(&rt, "tickets-tab") && has(&rt, "tickets-find"));
    assert!(!has(&rt, "tickets-tab-open") && !has(&rt, "tickets-filter"));
    pick(&mut rt, "tickets-tab", "tab", 3);
    assert_eq!(on_top(&mut rt, |t| t.tab), Some(Tab::Done));
    assert!(!has(&rt, "pick-tab-0"));
    click(&mut rt, "tickets-find");
    assert!(has(&rt, "tickets-filter"));
}

#[test]
fn a_menu_is_a_sheet_on_the_phone() {
    let mut rt = listed(PHONE);
    click(&mut rt, "tickets-sort");
    assert!(has(&rt, "pick-sort-0") && shows(&rt, "Recently updated"), "{:?}", texts(&rt));
    compare(&mut rt, "tickets-sort-phone");
    click(&mut rt, "pick-sort-2");
    assert!(!has(&rt, "pick-sort-0"));
    assert!(shows(&rt, "Recently updated ▾"), "{:?}", texts(&rt));
}

#[test]
fn a_row_opens_the_ticket_page_and_back_returns_to_the_list() {
    for size in [PHONE, WIDE] {
        let mut rt = listed(size);
        click(&mut rt, "tickets-row-t-55");
        until(&mut rt, |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, super::super::ticket::Read::Loading)));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-55")));
        click(&mut rt, "back");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
    }
}

#[test]
fn the_phone_bar_and_the_mac_left_column_open_the_list() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    click(&mut rt, "bar-tickets");
    until(&mut rt, settled);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
    assert!(!has(&rt, "stub"));
    assert!(rows(&rt).contains(&"t-55".to_owned()));

    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDE);
    click(&mut rt, "side-tickets");
    until(&mut rt, settled);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
    assert!(has(&rt, "side-tickets") && !has(&rt, "stub"));
}

#[test]
fn a_failed_read_offers_try_again() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/tickets", "not a list");
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    assert!(has(&rt, "tickets-error") && has(&rt, "tickets-try-again"));
}
