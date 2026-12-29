use std::sync::Arc;

use rune::Runtime;

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, NOW, PHONE, WIDE, click, compare, has, home_settled, kept, read, rect, runtime,
    texts, until,
};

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
pub(crate) fn listed(size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, size);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

/// The ids of the rows drawn, in order.
fn rows(rt: &Runtime<State>) -> Vec<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .filter_map(|k| k.strip_prefix("tickets-row-").map(str::to_owned))
        .collect()
}

fn on_drawn<T: 'static>(rt: &mut Runtime<State>, f: impl FnOnce(&Tickets) -> T) -> Option<T> {
    read(rt, |st| drawn(st).map(f))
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
    for (tab, name, n) in [
        ("open", "Open", "11"),
        ("running", "Running", "4"),
        ("parked", "Parked", "2"),
        ("done", "Done", "6"),
    ] {
        assert!(has(&rt, &format!("tickets-tab-{tab}")));
        let at = shown
            .iter()
            .position(|t| t == name)
            .unwrap_or_else(|| panic!("{name}: {shown:?}"));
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
fn a_menu_opens_with_a_ticket_beside_the_list() {
    let mut rt = listed(WIDEST);
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| {
        matches!(st.top(), Screen::Ticket(t)
            if !matches!(t.read, crate::ui::ticket::Read::Loading))
    });
    click(&mut rt, "tickets-state");
    assert!(
        has(&rt, "pick-state-0"),
        "the State menu's choices are not drawn"
    );
}

#[test]
fn the_menus_set_each_filter_on_the_mac() {
    let mut rt = listed(WIDEST);
    for pill in [
        "tickets-state",
        "tickets-labels",
        "tickets-milestone",
        "tickets-kind",
        "tickets-sort",
    ] {
        assert!(has(&rt, pill), "{pill}");
    }
    assert!(!has(&rt, "tickets-filters"));
    // Kind: All kinds, Task, Bug.
    pick(&mut rt, "tickets-kind", "kind", 2);
    assert_eq!(rows(&rt), ["t-38"]);
    pick(&mut rt, "tickets-kind", "kind", 0);
    // Repo, on the switch: All, Fiber, Yard.
    click(&mut rt, "tickets-repo-example/yard");
    assert!(
        rows(&rt)
            .iter()
            .all(|id| ["t-44", "t-52", "t-38", "t-56"].contains(&id.as_str())),
        "{:?}",
        rows(&rt)
    );
    click(&mut rt, "tickets-repo-all");
    // Milestone: All milestones, then by rank and name, then No milestone.
    let ms = on_drawn(&mut rt, |t| milestones(t.list())).unwrap();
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
    let labels = on_drawn(&mut rt, |t| {
        sorted_set(
            t.list()
                .iter()
                .flat_map(|x| x.labels.iter().map(String::as_str)),
        )
    })
    .unwrap();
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
        assert!(
            has(&rt, &format!("tickets-group-{group}")),
            "{group}: {:?}",
            texts(&rt)
        );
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
        let t = drawn(st)?;
        entries(t, Pick::Filters)
            .iter()
            .position(|e| matches!(e, Entry::Choice { label, .. } if label == "Bug"))
    });
    click(
        &mut rt,
        &format!("pick-filters-{}", bug.expect("a Bug choice")),
    );
    assert_eq!(rows(&rt), ["t-38"]);

    // On the phone the tabs are one menu and the filter a search button.
    let mut rt = listed(PHONE);
    assert!(has(&rt, "tickets-tab") && has(&rt, "tickets-find"));
    crate::ui::icons::assert_glyph(&rt, "tickets-find", "Filter tickets");
    assert!(!has(&rt, "tickets-tab-open") && !has(&rt, "tickets-filter"));
    pick(&mut rt, "tickets-tab", "tab", 3);
    assert_eq!(on_drawn(&mut rt, |t| t.tab), Some(Tab::Done));
    assert!(!has(&rt, "pick-tab-0"));
    click(&mut rt, "tickets-find");
    assert!(has(&rt, "tickets-filter"));
}

#[test]
fn a_menu_is_a_sheet_on_the_phone() {
    let mut rt = listed(PHONE);
    click(&mut rt, "tickets-sort");
    assert!(
        has(&rt, "pick-sort-0") && shows(&rt, "Recently updated"),
        "{:?}",
        texts(&rt)
    );
    compare(&mut rt, "tickets-sort-phone");
    click(&mut rt, "pick-sort-2");
    assert!(!has(&rt, "pick-sort-0"));
    assert!(shows(&rt, "Recently updated"), "{:?}", texts(&rt));
}

#[test]
fn a_long_sheet_on_the_phone_scrolls_to_its_last_row() {
    let mut rt = listed(PHONE);
    click(&mut rt, "tickets-filters");
    let last = on_drawn(&mut rt, |t| {
        entries(t, Pick::Filters)
            .iter()
            .rposition(|e| matches!(e, Entry::Choice { .. }))
    })
    .flatten()
    .expect("Filters has choices");
    let last = format!("pick-filters-{last}");
    // A finger drags the sheet up, several times over.
    let [x, y, w, _] = rect(&rt, "pick-filters-1");
    let (x, y) = (x + w / 2.0, 600.0_f32.max(y));
    for _ in 0..8 {
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        for n in 1..=8 {
            rt.touch(
                1,
                rune::TouchPhase::Moved,
                x,
                y - 60.0 * n as f32,
                0.05 * f64::from(n),
            );
        }
        rt.touch(1, rune::TouchPhase::Ended, x, y - 480.0, 0.5);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }
    let [_, top, _, height] = rect(&rt, "picker-tickets-filters-dialog");
    let row = crate::ui_tests::element(&rt, &last);
    assert!(
        row.as_ref()
            .is_some_and(|e| e.visible[3] > 0.0 && e.visible[1] + e.visible[3] <= top + height),
        "{last} is not reached: {:?}; first row {:?}",
        row.map(|e| (e.rect, e.visible)),
        crate::ui_tests::element(&rt, "pick-filters-1").map(|e| (e.rect, e.visible)),
    );
}

/// Drags a finger up from `from` by `by` points, as a scroll does.
fn drag_up(rt: &mut Runtime<State>, from: &str, by: f32) {
    let [x, y, w, h] = rect(rt, from);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for n in 1..=8 {
        let at = y - by * n as f32 / 8.0;
        rt.touch(1, rune::TouchPhase::Moved, x, at, 0.05 * f64::from(n));
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y - by, 0.5);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

#[test]
fn every_sheet_stays_inside_the_safe_area_and_its_last_row_can_be_pressed() {
    // Short enough, between a status bar and a home indicator, that State and Filters overflow.
    let (size, safe) = ((390.0, 420.0), [59.0, 0.0, 34.0, 0.0]);
    for (pill, pick_) in [
        ("tickets-tab", Pick::Tab),
        ("tickets-state", Pick::State),
        ("tickets-filters", Pick::Filters),
        ("tickets-sort", Pick::Sort),
    ] {
        let mut rt = listed(size);
        rt.set_safe_area(safe);
        rt.frame(1.0 / 60.0);
        if !has(&rt, pill) {
            assert_eq!(pill, "tickets-tab", "{pill} is not drawn");
            continue;
        }
        click(&mut rt, pill);
        let name = pick_.name();
        let n = on_drawn(&mut rt, |t| {
            entries(t, pick_)
                .iter()
                .rposition(|e| matches!(e, Entry::Choice { .. }))
        })
        .flatten()
        .expect("choices");
        let last = format!("pick-{name}-{n}");
        let panel = format!("picker-tickets-{name}-dialog");
        let [_, top, _, height] = rect(&rt, &panel);
        assert!(
            top >= safe[0] && top + height <= size.1 - safe[2],
            "{name}: the sheet at {top}, {height} tall, leaves the safe area"
        );
        // The first row of every sheet is its first entry, or the one under its heading.
        let first = if has(&rt, &format!("pick-{name}-0")) {
            format!("pick-{name}-0")
        } else {
            format!("pick-{name}-1")
        };
        for _ in 0..12 {
            let [_, y, _, h] = rect(&rt, &last);
            if y + h <= top + height {
                break;
            }
            let from = crate::ui_tests::on_screen(&rt)
                .into_iter()
                .filter_map(|e| e.key)
                .filter(|k| k.starts_with(&format!("pick-{name}-")))
                .find(|k| {
                    let [_, y, _, h] = rect(&rt, k);
                    y >= top + height / 2.0 && y + h <= top + height
                })
                .unwrap_or_else(|| first.clone());
            drag_up(&mut rt, &from, 120.0);
            assert!(has(&rt, &panel), "{name}: a drag picked a row");
        }
        let [_, y, _, h] = rect(&rt, &last);
        assert!(y + h <= top + height, "{name}: {last} is not reached");
        let chosen = |rt: &mut Runtime<State>| {
            on_drawn(rt, |t| {
                matches!(entries(t, pick_)[n], Entry::Choice { on: true, .. })
            })
            .expect("the screen")
        };
        assert!(!chosen(&mut rt), "{name}: {last} was already picked");
        crate::ui_tests::finger_tap(&mut rt, &last);
        assert!(!has(&rt, &panel), "{name}: the sheet stays open");
        assert!(chosen(&mut rt), "{name}: {last} was not picked");
    }
}

fn ticket_ready(st: &State, id: &str) -> bool {
    matches!(st.top(), Screen::Ticket(t) if t.id == id && !matches!(t.read, super::super::ticket::Read::Loading))
}

#[test]
fn a_row_opens_the_ticket_page_below_900_and_back_returns_to_the_list() {
    let mut rt = listed(PHONE);
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    assert!(!has(&rt, "ticket-close"));
    crate::ui::icons::assert_glyph(&rt, "back", "Back");
    click(&mut rt, "back");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
}

#[test]
fn from_900_a_row_opens_a_card_beside_the_list_that_closes_or_opens_as_a_page() {
    let mut rt = listed(WIDE);
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    // The list stays drawn beside the card.
    assert!(has(&rt, "card") && has(&rt, "ticket-close") && has(&rt, "ticket-page"));
    crate::ui::icons::assert_glyph(&rt, "ticket-close", "Close");
    assert!(has(&rt, "tickets-row-t-55"), "{:?}", texts(&rt));
    assert!(!has(&rt, "back"));
    // Another row replaces the card.
    let other = rows(&rt).into_iter().find(|r| r != "t-55").unwrap();
    click(&mut rt, &format!("tickets-row-{other}"));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == other && !matches!(t.read, super::super::ticket::Read::Loading)),
    );
    assert!(has(&rt, "card"));
    click(&mut rt, "ticket-close");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
    assert!(!has(&rt, "card"));
    // Open as a page: the same ticket fills the window with a Back.
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    click(&mut rt, "ticket-page");
    assert!(!has(&rt, "card") && !has(&rt, "ticket-close") && has(&rt, "back"));
    assert!(read(&mut rt, |st| ticket_ready(st, "t-55")));
    click(&mut rt, "back");
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
}

#[test]
fn from_900_the_card_sits_beside_the_list_and_never_covers_it() {
    // The left column is at 300. The card is 560 while the list keeps 320 (from 1204), narrows
    // with the window to 460, and holds there from 900 (console-api.md, Tickets "A press", and
    // Two cards): the list takes what is left.
    for width in [900.0, 960.0, 1079.0, 1095.0, 1096.0, 1150.0, 1200.0, 1300.0] {
        let mut rt = listed((width, 800.0));
        click(&mut rt, "tickets-row-t-55");
        until(&mut rt, |st| ticket_ready(st, "t-55"));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let main = rect(&rt, "main");
        let card = rect(&rt, "card");
        assert!(card[0] + card[2] <= width + 0.5, "{width}: card {card:?}");
        // Side by side with no overlap: the list is not covered.
        assert!(
            card[0] >= main[0] + main[2] - 0.5,
            "{width}: main {main:?} card {card:?}"
        );
        assert!(main[2] > 0.0, "{width}: main {main:?}");
        // The card is 560 at first and never under 460 (each with its 8 points of room).
        let want = (width - 300.0 - 320.0 - 16.0).clamp(460.0, 560.0) + 8.0;
        assert_eq!(card[2], want, "{width}: card {card:?}");
        if width >= 1096.0 {
            assert!(main[2] >= 320.0 + 8.0, "{width}: main {main:?}");
        }
        assert!(has(&rt, "tickets-row-t-55"), "{width}");
    }
}

#[test]
fn dragging_the_cards_edge_resizes_the_ticket() {
    let mut rt = listed(WIDEST);
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    rt.frame(1.0);
    let [x, y, w, h] = rect(&rt, "card");
    // The boundary is the room just before the card, as the thread's is.
    let x = x - crate::ui::CARD_GAP / 2.0;
    rt.pointer_down(x, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x - 40.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x - 40.0, y + h / 2.0);
    rt.frame(1.0);
    assert_eq!(rect(&rt, "card")[2], w + 40.0);
}

#[test]
fn the_ticket_beside_the_list_draws_with_its_boundary() {
    let mut rt = listed((1400.0, 800.0));
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    for _ in 0..4 {
        rt.frame(1.0);
    }
    compare(&mut rt, "tickets-card-wide");
}

#[test]
fn the_folds_follow_the_width_the_list_is_drawn_in() {
    // A window of 1100 with the left column at 300 draws the list, a card with 8 points of room
    // at its right, 792 wide: the menus fold.
    let mut rt = listed(MAC);
    assert!(has(&rt, "tickets-filters") && !has(&rt, "tickets-labels"));
    // At 1108 and the left column narrowed to 180 the list is 920 wide: the four menus show.
    rt.set_viewport((1108.0, 800.0), 2.0);
    rt.update(|st, _| st.widths.left = 180.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tickets-labels") && has(&rt, "tickets-kind") && !has(&rt, "tickets-filters"));
    // Widened to 340 it is 760 wide: folded again, the tabs still showing.
    rt.update(|st, _| st.widths.left = 340.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tickets-filters") && has(&rt, "tickets-tab-open"));
    // A card beside the list takes its share: at 1280 the list is 1280-300-560-16 = 404 wide, so
    // the tabs fold into one menu, while with no card it is 972 wide and nothing folds.
    let mut rt = listed(WIDEST);
    assert!(has(&rt, "tickets-labels") && has(&rt, "tickets-tab-open"));
    click(&mut rt, "tickets-row-t-55");
    until(&mut rt, |st| ticket_ready(st, "t-55"));
    assert!(
        has(&rt, "tickets-filters") && !has(&rt, "tickets-labels"),
        "{:?}",
        texts(&rt)
    );
    // The list's own width is capped at 1000 however wide the window.
    let mut rt = listed((1800.0, 900.0));
    rt.update(|st, _| st.widths.left = 180.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tickets-labels"));
}

#[test]
fn a_running_row_shows_its_host_and_a_parked_row_its_taker_and_park_age() {
    let mut rt = listed(WIDEST);
    let rows_of = |rt: &mut Runtime<State>| {
        read(rt, |st| match &drawn(st).unwrap().read {
            Read::Ready(v) => v.clone(),
            _ => vec![],
        })
    };
    let all = rows_of(&mut rt);
    let running = all.iter().find(|x| x.id == "t-44").unwrap();
    assert_eq!(
        doing(running, NOW).unwrap().0.rsplit(" on ").next(),
        Some("mac")
    );
    let parked = all.iter().find(|x| x.id == "t-49").unwrap();
    let (words, warn) = doing(parked, NOW).unwrap();
    assert!(
        warn && words.starts_with("for surveyor: questions, "),
        "{words}"
    );
    assert!(
        words.ends_with(&crate::time::ago(parked.park.as_ref().unwrap().since, NOW)),
        "{words}"
    );
    // The same words are drawn on the rows.
    let drawn = texts(&rt);
    assert!(drawn.iter().any(|t| t.contains("on mac")), "{drawn:?}");
    assert!(
        drawn
            .iter()
            .any(|t| t.contains("for surveyor: questions, ") && t.ends_with("ago")),
        "{drawn:?}"
    );
    click(&mut rt, "tickets-tab-parked");
    assert!(
        texts(&rt)
            .iter()
            .any(|t| t.contains("for flywheel: merge conflict, "))
    );
}

#[test]
fn a_row_ages_from_when_it_was_filed_not_its_latest_event() {
    let mut rt = listed(WIDEST);
    let x = read(&mut rt, |st| match &drawn(st).unwrap().read {
        Read::Ready(v) => v.iter().find(|x| x.id == "t-47").cloned(),
        _ => None,
    })
    .unwrap();
    let made = crate::time::ago(x.created_at.unwrap(), NOW);
    let touched = crate::time::ago(x.updated_at.unwrap(), NOW);
    assert_ne!(made, touched);
    let drawn = texts(&rt);
    assert!(drawn.contains(&made), "{made}: {drawn:?}");
}

#[test]
fn the_urgent_chip_says_why_to_a_screen_reader_and_in_a_tooltip() {
    let mut rt = listed(WIDEST);
    let rows: Vec<Ticket> = read(&mut rt, |st| match &drawn(st).unwrap().read {
        Read::Ready(v) => v.clone(),
        _ => vec![],
    });
    let own = rows.iter().find(|x| x.id == "t-52").unwrap().urgent_why();
    assert_eq!(
        own,
        "urgent, set by surveyor: the backup test fails every ticket's check"
    );
    let inherited = rows.iter().find(|x| x.id == "t-47").unwrap().urgent_why();
    assert_eq!(inherited, "urgent, as t-52 is");
    let labels: Vec<String> = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .filter_map(|e| e.label)
        .collect();
    assert!(
        labels.contains(&own) && labels.contains(&inherited),
        "{labels:?}"
    );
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
    click(&mut rt, "home-tickets");
    until(&mut rt, settled);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Tickets(_))));
    assert!(has(&rt, "home-tickets") && !has(&rt, "stub"));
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

#[test]
fn the_list_opened_again_draws_the_last_read_at_once_and_keeps_it_when_the_read_fails() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    let first = rows(&rt);
    assert!(!first.is_empty());
    // Opened again while its read is held: the last list is drawn, not Loading.
    fake.hold_reads("/api/tickets");
    let held = read(&mut rt, |st| st.ran);
    rt.update(|st, _| open(st));
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, settled));
    assert_eq!(rows(&rt), first);
    // The held read lands: the screen waits for its callback, not for the fake's answer.
    fake.release_reads();
    until(&mut rt, |st| st.ran > held);
    assert_eq!(rows(&rt), first);
    // Opened again and the read fails: the last list stays, with no error, once the failed
    // answer has been applied.
    fake.fail_reads("/api/tickets", Some(500));
    let failing = read(&mut rt, |st| st.ran);
    rt.update(|st, _| open(st));
    until(&mut rt, |st| st.ran > failing);
    assert_eq!(rows(&rt), first);
    assert!(!has(&rt, "tickets-error"));
}

#[test]
fn done_reads_the_closed_tickets_when_opened_and_the_next_page_at_the_lists_end() {
    let fake = Arc::new(Fake::console());
    let row = |n: u32, state: &str| {
        format!(
            r#"{{"id": "t-{n}", "title": "Ticket {n}", "state": "{state}", "group": "{state}"}}"#
        )
    };
    fake.serve(
        "/api/tickets",
        format!(r#"{{"tickets": [{}]}}"#, row(10, "ready")),
    );
    let first = format!(
        r#"{{"tickets": [{}, {}], "next_before": "t-8"}}"#,
        row(9, "done"),
        row(8, "done")
    );
    fake.serve("/api/tickets?state=closed", first);
    let last = format!(
        r#"{{"tickets": [{}], "next_before": null}}"#,
        row(3, "done")
    );
    fake.serve("/api/tickets?state=closed&before=t-8", last);
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    // Open asks for no closed ticket.
    assert!(
        !fake.asked().iter().any(|p| p.contains("state=closed")),
        "{:?}",
        fake.asked()
    );
    assert_eq!(rows(&rt), ["t-10"]);
    click(&mut rt, "tickets-tab-done");
    // The first page lands, its foot comes into view and the next page follows; then the
    // last page leaves no foot to read from.
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.closed_read && t.next_before.is_none() && !t.paging)
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-9", "t-8", "t-3"]);
    assert!(!has(&rt, "tickets-more"));
    let closed: Vec<String> = fake
        .asked()
        .into_iter()
        .filter_map(|url| url.split_once("/api/").map(|(_, p)| p.to_owned()))
        .filter(|p| p.contains("state=closed"))
        .collect();
    assert_eq!(
        closed,
        ["tickets?state=closed", "tickets?state=closed&before=t-8"]
    );
}

/// t-1189: a ticket closed after Done read its pages shows up on the next tick; the older pages
/// read stay, and a ticket that was reopened and is open now is not drawn twice.
#[test]
fn done_shows_a_ticket_closed_since_on_the_next_tick_and_keeps_the_older_pages() {
    let fake = Arc::new(Fake::console());
    let row = |n: u32, state: &str| {
        format!(
            r#"{{"id": "t-{n}", "title": "Ticket {n}", "state": "{state}", "group": "{state}"}}"#
        )
    };
    fake.serve(
        "/api/tickets",
        format!(r#"{{"tickets": [{}]}}"#, row(10, "ready")),
    );
    let first = format!(
        r#"{{"tickets": [{}, {}], "next_before": "t-8"}}"#,
        row(9, "done"),
        row(8, "done")
    );
    fake.serve("/api/tickets?state=closed", first);
    let last = format!(
        r#"{{"tickets": [{}], "next_before": null}}"#,
        row(3, "done")
    );
    fake.serve("/api/tickets?state=closed&before=t-8", last);
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    click(&mut rt, "tickets-tab-done");
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.closed_read && t.next_before.is_none() && !t.paging)
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-9", "t-8", "t-3"]);
    // t-11 closes on the server: the first page now leads with it.
    let fresh = format!(
        r#"{{"tickets": [{}, {}], "next_before": "t-9"}}"#,
        row(11, "done"),
        row(9, "done")
    );
    fake.serve("/api/tickets?state=closed", fresh);
    rt.update(|st, _| {
        crate::ui::tickets::tick(st);
    });
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.closed.iter().any(|x| x.id == "t-11"))
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-11", "t-9", "t-8", "t-3"]);
}

/// t-1255: the filter's edit hook gives nothing, and does not panic, with no list open.
#[test]
fn the_filter_hook_is_none_with_no_list_open() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(filter_edit(&mut rt.state, 1).is_none());
}

#[test]
fn refreshed_first_page_keeps_exhausted_cursor_after_all_old_pages_were_read() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    let ticket = |n: u32| -> crate::client::tickets::Ticket {
        serde_json::from_value(
            serde_json::json!({"id": format!("t-{n}"), "title": "Ticket", "state": "done"}),
        )
        .unwrap()
    };
    rt.update(|st, _| {
        let uid = drawn(st).unwrap().uid;
        let t = find(st, uid).unwrap();
        t.closed = (1..=60).rev().map(ticket).collect();
        t.closed_read = true;
        t.next_before = None;
        refreshed(
            st,
            uid,
            0,
            Some(((62..=111).rev().map(ticket).collect(), Some("t-62".into()))),
        );
        assert_eq!(find(st, uid).unwrap().next_before.as_deref(), Some("t-62"));
        paged(
            st,
            uid,
            0,
            Some(((12..=61).rev().map(ticket).collect(), Some("t-12".into()))),
        );
        assert_eq!(
            find(st, uid)
                .unwrap()
                .closed
                .iter()
                .filter(|t| t.id == "t-61")
                .count(),
            1
        );
        let t = find(st, uid).unwrap();
        t.closed = (1..=50).rev().map(ticket).collect();
        t.next_before = None;
        refreshed(
            st,
            uid,
            0,
            Some(((1..=50).rev().map(ticket).collect(), Some("t-1".into()))),
        );
        assert_eq!(find(st, uid).unwrap().next_before, None);
    });
}

#[test]
fn reopening_done_refreshes_first_page_without_requesting_the_next() {
    let fake = Arc::new(Fake::console());
    fake.hold_reads("/api/tickets?state=closed");
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt.update(|st, _| {
        let uid = drawn(st).unwrap().uid;
        let t = find(st, uid).unwrap();
        t.closed_read = true;
        t.next_before = Some("t-8".into());
        apply(st, uid, Act::Tab(Tab::Done));
    });
    let start = std::time::Instant::now();
    while fake.blocked() == 0 {
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let asked = fake.asked();
    assert!(
        asked
            .iter()
            .any(|url| url.ends_with("/api/tickets?state=closed")),
        "{asked:?}"
    );
    assert!(
        !asked.iter().any(|url| url.contains("before=t-8")),
        "{asked:?}"
    );
    fake.release_reads();
}

#[test]
fn refreshed_page_replaces_cursor_when_its_old_cursor_was_reopened() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    let ticket = |n: u32, state: &str| -> crate::client::tickets::Ticket {
        serde_json::from_value(
            serde_json::json!({"id": format!("t-{n}"), "title": "Ticket", "state": state}),
        )
        .unwrap()
    };
    rt.update(|st, _| {
        let uid = drawn(st).unwrap().uid;
        let t = find(st, uid).unwrap();
        t.closed = vec![
            ticket(52, "done"),
            ticket(48, "done"),
            ticket(47, "done"),
            ticket(51, "done"),
        ];
        t.open = vec![ticket(51, "ready")];
        t.closed_read = true;
        t.next_before = Some("t-51".into());
        let uid = t.uid;
        refreshed(
            st,
            uid,
            0,
            Some((
                vec![ticket(52, "done"), ticket(50, "done")],
                Some("t-50".into()),
            )),
        );
        assert_eq!(find(st, uid).unwrap().next_before.as_deref(), Some("t-47"));
        paged(st, uid, 0, Some((vec![ticket(46, "done")], None)));
        let ids: Vec<_> = find(st, uid)
            .unwrap()
            .closed
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["t-52", "t-50", "t-48", "t-47", "t-46"]);
        let t = find(st, uid).unwrap();
        t.closed = vec![ticket(52, "done"), ticket(51, "done")];
        t.next_before = Some("t-51".into());
        refreshed(
            st,
            uid,
            0,
            Some((
                vec![ticket(52, "done"), ticket(50, "done")],
                Some("t-50".into()),
            )),
        );
        assert_eq!(find(st, uid).unwrap().next_before.as_deref(), Some("t-50"));
        paged(
            st,
            uid,
            0,
            Some((vec![ticket(50, "done"), ticket(49, "done")], None)),
        );
        let ids: Vec<_> = find(st, uid)
            .unwrap()
            .closed
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["t-52", "t-50", "t-49"]);
    });
}

#[test]
fn done_waits_for_the_new_footer_to_be_visible_before_reading_another_page() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/tickets", r#"{"tickets": []}"#);
    let rows = (1..=50)
        .map(|n| format!(r#"{{"id":"t-{n}","title":"Ticket {n}","state":"done","group":"done"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    fake.serve(
        "/api/tickets?state=closed",
        format!(r#"{{"tickets":[{rows}],"next_before":"t-1"}}"#),
    );
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    fake.hold_reads("/api/tickets?state=closed");
    click(&mut rt, "tickets-tab-done");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "tickets-more"));
    fake.release_reads();
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.closed_read && !t.paging)
    });
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!fake.asked().iter().any(|p| p.contains("before=t-1")));
}

#[test]
fn done_loads_next_page_when_first_page_finishes_after_footer_is_visible() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/tickets", r#"{"tickets": []}"#);
    fake.serve(
        "/api/tickets?state=closed",
        r#"{"tickets": [{"id":"t-9","title":"Nine","state":"done","group":"done"}], "next_before":"t-9"}"#,
    );
    fake.serve(
        "/api/tickets?state=closed&before=t-9",
        r#"{"tickets": [], "next_before":null}"#,
    );
    let mut rt = home(&fake, WIDEST);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    fake.hold_reads("/api/tickets?state=closed");
    click(&mut rt, "tickets-tab-done");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "tickets-more"));
    fake.release_reads();
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.closed_read && t.next_before.is_none() && !t.paging)
    });
}

#[path = "tickets_beside_tests.rs"]
mod beside;

#[test]
fn a_finished_milestone_is_offered_only_while_done_tickets_show() {
    let ticket = |id: &str, state: &str, milestone: &str| -> Ticket {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "state": state, "milestone": milestone,
        }))
        .unwrap()
    };
    let mut t = Tickets::new(String::new(), 1);
    t.read = Read::Ready(vec![
        ticket("t-1", "ready", "live"),
        ticket("t-2", "done", "finished"),
    ]);
    let offered = |t: &Tickets| -> Vec<String> {
        entries(t, Pick::Milestone)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Choice { label, .. } => Some(label),
                Entry::Group(_) => None,
            })
            .collect()
    };
    assert_eq!(offered(&t), ["All milestones", "live", "No milestone"]);
    let both = ["All milestones", "finished", "live", "No milestone"];
    t.tab = Tab::Done;
    assert_eq!(offered(&t), both);
    t.tab = Tab::Open;
    t.state = Some(Kind::Done);
    assert_eq!(offered(&t), both);
}
