//! The Tickets list with a ticket open beside it (t-1599): its menus, their choices, its read
//! on Home's schedule, and a full ticket page over it.

use super::*;

/// The list with t-55 open in the card beside it.
fn open_beside(rt: &mut Runtime<State>) {
    click(rt, "tickets-row-t-55");
    until(rt, |st| {
        matches!(st.top(), Screen::Ticket(t)
            if !matches!(t.read, crate::ui::ticket::Read::Loading))
    });
}

fn beside(size: (f32, f32)) -> Runtime<State> {
    let mut rt = listed(size);
    open_beside(&mut rt);
    assert!(has(&rt, "card"));
    rt
}

fn ticket_stays(rt: &mut Runtime<State>) {
    assert!(has(rt, "card"));
    assert!(read(rt, |st| crate::ui::ticket_card(st.top())));
}

#[test]
fn every_menu_the_list_shows_opens_with_a_ticket_beside_it() {
    // At the Mac's size the list is narrow and folds its menus; a wide window shows each.
    for (size, pills) in [
        (MAC, &["tab", "state", "filters", "sort"][..]),
        (
            (2000.0, 900.0),
            &["state", "labels", "milestone", "kind", "repo", "sort"][..],
        ),
    ] {
        for pill in pills {
            let mut rt = beside(size);
            click(&mut rt, &format!("tickets-{pill}"));
            // The Filters menu starts with a group's name, so its first choice is entry 1.
            let first = usize::from(*pill == "filters");
            assert!(
                has(&rt, &format!("pick-{pill}-{first}")),
                "{pill} at {size:?}"
            );
        }
    }
}

#[test]
fn a_choice_with_a_ticket_open_changes_the_list_and_keeps_the_ticket() {
    let mut rt = beside(MAC);
    let before = rows(&rt);
    // State's second entry is the first state after "Any".
    pick(&mut rt, "tickets-state", "state", 1);
    let filtered = rows(&rt);
    assert_ne!(filtered, before);
    assert!(!has(&rt, "pick-state-0"));
    ticket_stays(&mut rt);

    let mut rt = beside(MAC);
    // Sort's second entry is oldest first.
    pick(&mut rt, "tickets-sort", "sort", 1);
    assert_ne!(rows(&rt), before);
    assert!(!has(&rt, "pick-sort-0"));
    ticket_stays(&mut rt);
}

#[test]
fn done_with_a_ticket_open_reads_the_first_closed_page_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, MAC);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    open_beside(&mut rt);
    rt.update(|st, _| {
        let uid = drawn(st).unwrap().uid;
        let t = find(st, uid).unwrap();
        t.closed_read = true;
        t.next_before = None;
    });
    fake.hold_reads("/api/tickets?state=closed");
    pick(&mut rt, "tickets-tab", "tab", 3);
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
    fake.release_reads();
    ticket_stays(&mut rt);
}

#[test]
fn the_list_beside_a_ticket_is_read_again_on_the_schedule() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, MAC);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    open_beside(&mut rt);
    assert!(!rows(&rt).iter().any(|id| id == "t-999"));
    fake.serve(
        "/api/tickets",
        r#"{"tickets": [{"id":"t-999","title":"New","state":"ready","group":"ready"}]}"#,
    );
    // Past the next scheduled read, on the frame clock.
    for _ in 0..(crate::ui::home::EVERY * 60.0) as u32 + 60 {
        rt.frame(1.0 / 60.0);
    }
    until(&mut rt, |st| {
        drawn(st).is_some_and(|t| t.open.iter().any(|x| x.id == "t-999"))
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-999"]);
    ticket_stays(&mut rt);
}

#[test]
fn a_full_ticket_page_over_the_list_draws_none_of_its_menus() {
    let mut rt = beside(MAC);
    click(&mut rt, "ticket-page");
    assert!(!has(&rt, "card"));
    for pick in [Pick::Tab, Pick::State, Pick::Filters, Pick::Sort] {
        // The list's pills are covered, so its menu is set open directly.
        rt.update(|st, _| {
            let uid = st
                .screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Tickets(t) => Some(t.uid),
                    _ => None,
                })
                .unwrap();
            find(st, uid).unwrap().picker = Some(pick);
        });
        rt.frame(1.0 / 60.0);
        let name = pick.name();
        let first = usize::from(pick == Pick::Filters);
        assert!(!has(&rt, &format!("pick-{name}-{first}")), "{name}");
    }
}
