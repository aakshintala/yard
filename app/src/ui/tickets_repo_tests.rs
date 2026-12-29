//! The repository switch, rendered (t-1706).

use std::sync::Arc;

use rune::Runtime;
use rune::prefs::Prefs;

use super::super::{Act, Filter, Tab, apply, arrive, drawn, open, settled};
use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, click, has, home_settled, kept, on_screen, read, runtime, selected, texts,
    until,
};

const YARD: &str = "tickets-repo-example/yard";
const FIBER: &str = "tickets-repo-example/fiber";
const ALL: &str = "tickets-repo-all";
const CLOSED: &str = "/api/tickets?state=closed";

fn home_on(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, prefs, size);
    rt.update(|st, _| super::super::super::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn listed_on(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    let mut rt = home_on(fake, prefs, size);
    rt.update(|st, _| open(st));
    until(&mut rt, settled);
    rt
}

/// The ids of the rows drawn, sorted.
fn rows(rt: &Runtime<State>) -> Vec<String> {
    let mut ids: Vec<String> = on_screen(rt)
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .filter_map(|k| k.strip_prefix("tickets-row-").map(str::to_owned))
        .collect();
    ids.sort();
    ids
}

fn times(rt: &Runtime<State>, words: &str) -> usize {
    texts(rt).iter().filter(|t| *t == words).count()
}

/// What the tabs count for `tab`, as the list holds it.
fn counted(rt: &mut Runtime<State>, tab: Tab) -> usize {
    read(rt, |st| drawn(st).unwrap().count(tab))
}

fn stored(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| crate::prefs::get::<String>(&st.prefs, KEPT_REPO))
}

/// A page of rows, each `(number, repository, state)`.
fn page(rows: &[(u32, &str, &str)], next: Option<&str>) -> String {
    let rows: Vec<_> = rows
        .iter()
        .map(|(n, full, state)| {
            serde_json::json!({"id": format!("t-{n}"), "title": format!("Ticket {n}"),
                "state": state, "repo": short(full), "repo_full": full})
        })
        .collect();
    serde_json::json!({"tickets": rows, "next_before": next}).to_string()
}

/// Whether the first closed page of the choice has landed.
fn done_read(st: &State) -> bool {
    drawn(st).is_some_and(|t| t.closed_read && !t.paging)
}

#[test]
fn the_switch_filters_the_rows_and_counts_at_a_phone_and_a_mac_width() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = listed_on(&fake, kept(KEPT), size);
        for key in [ALL, FIBER, YARD] {
            assert!(has(&rt, key), "{key} at {size:?}");
        }
        assert!(selected(&rt, "All"), "{size:?}");
        let every = rows(&rt);
        assert_eq!(every.len(), 11, "{size:?}");
        assert_line(&rt, size, "17 tickets");

        click(&mut rt, YARD);
        assert!(selected(&rt, "example/yard"), "{size:?}");
        assert_eq!(rows(&rt), ["t-38", "t-44", "t-52", "t-56"], "{size:?}");
        assert_eq!(counted(&mut rt, Tab::Open), 4);
        assert_eq!(counted(&mut rt, Tab::Running), 2);
        assert_eq!(counted(&mut rt, Tab::Parked), 1);
        assert_eq!(counted(&mut rt, Tab::Done), 3);
        assert_line(&rt, size, "7 tickets");

        click(&mut rt, FIBER);
        assert_eq!(rows(&rt).len(), 7, "{size:?}");
        assert_line(&rt, size, "10 tickets");

        click(&mut rt, ALL);
        assert_eq!(rows(&rt), every, "{size:?}");
        assert_eq!(counted(&mut rt, Tab::Done), 6);
    }
}

/// The "<n> tickets" line beside the title; a phone's header has none.
fn assert_line(rt: &Runtime<State>, size: (f32, f32), words: &str) {
    let drawn = usize::from(size != PHONE);
    assert_eq!(times(rt, words), drawn, "{:?}", texts(rt));
}

#[test]
fn rows_name_their_repository_only_with_all_chosen() {
    let fake = Arc::new(Fake::console());
    let mut rt = listed_on(&fake, kept(KEPT), PHONE);
    // The switch's own choice, and one line on each of the 4 and 7 open rows.
    assert_eq!((times(&rt, "Yard"), times(&rt, "Fiber")), (5, 8));
    click(&mut rt, YARD);
    assert_eq!((times(&rt, "Yard"), times(&rt, "Fiber")), (1, 1));
}

#[test]
fn two_repositories_of_one_short_name_are_named_in_full() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/tickets",
        page(&[(1, "a/fiber", "ready"), (2, "b/fiber", "ready")], None),
    );
    let rt = listed_on(&fake, kept(KEPT), PHONE);
    assert_eq!((times(&rt, "a/fiber"), times(&rt, "b/fiber")), (2, 2));
    assert_eq!(times(&rt, "Fiber"), 0);
}

#[test]
fn one_repository_or_none_sent_draws_no_switch() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/tickets", page(&[(1, "a/yard", "ready")], None));
    let rt = listed_on(&fake, kept(KEPT), PHONE);
    assert!(!has(&rt, ALL));
    // All is what is chosen, so the row still names its repository.
    assert_eq!(times(&rt, "Yard"), 1);

    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/tickets",
        r#"{"tickets": [{"id": "t-1", "title": "T", "state": "ready", "repo": "yard"}]}"#,
    );
    let rt = listed_on(&fake, kept(KEPT), PHONE);
    assert!(!has(&rt, ALL));
    assert_eq!(rows(&rt), ["t-1"]);
    assert_eq!((times(&rt, "Yard"), times(&rt, "yard")), (0, 0));
}

#[test]
fn a_kept_repository_with_no_ticket_read_stands_at_all_and_stays_stored() {
    let fake = Arc::new(Fake::console());
    let mut prefs = kept(KEPT);
    crate::prefs::set(&mut prefs, KEPT_REPO, &Some("example/gone")).unwrap();
    let mut rt = listed_on(&fake, prefs, PHONE);
    assert!(selected(&rt, "All"));
    assert_eq!(rows(&rt).len(), 11);
    assert_eq!(stored(&mut rt).as_deref(), Some("example/gone"));
}

#[test]
fn the_choice_holds_after_a_relaunch_and_a_filtered_arrival_leaves_it() {
    for size in [PHONE, MAC] {
        let name = format!("yard-tickets-repo-{}-{}", std::process::id(), size.0);
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let fake = Arc::new(Fake::console());
        let mut prefs = Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = listed_on(&fake, prefs, size);
        click(&mut rt, FIBER);
        let fiber = rows(&rt);
        drop(rt);

        let mut rt = listed_on(&fake, Prefs::at(&file), size);
        assert!(selected(&rt, "example/fiber"), "{size:?}");
        assert_eq!(rows(&rt), fiber, "{size:?}");

        // The Lanes milestone holds yard's tickets, which the kept choice would hide.
        rt.update(|st, _| arrive(st, Filter::Milestone("Lanes".into()), Tab::Open));
        until(&mut rt, settled);
        assert!(selected(&rt, "All"), "{size:?}");
        assert_eq!(rows(&rt), ["t-38", "t-44"], "{size:?}");
        assert_eq!(stored(&mut rt).as_deref(), Some("example/fiber"));
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        assert_eq!(rows(&rt), fiber, "{size:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn a_kept_repository_holds_after_a_relaunch_while_it_is_the_only_one_read() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/tickets", page(&[(10, "a/fiber", "ready")], None));
        fake.serve(
            CLOSED,
            page(&[(9, "a/yard", "done"), (8, "a/fiber", "done")], None),
        );
        fake.serve(
            "/api/tickets?state=closed&repo=a/fiber",
            page(&[(8, "a/fiber", "done")], None),
        );
        let mut prefs = kept(KEPT);
        crate::prefs::set(&mut prefs, KEPT_REPO, &Some("a/fiber")).unwrap();
        let mut rt = listed_on(&fake, prefs, size);
        assert!(!has(&rt, ALL), "{size:?}");
        assert_eq!(rows(&rt), ["t-10"], "{size:?}");
        assert_eq!(times(&rt, "Fiber"), 0, "{size:?}");

        rt.update(|st, _| {
            let uid = drawn(st).unwrap().uid;
            apply(st, uid, Act::Tab(Tab::Done));
        });
        until(&mut rt, done_read);
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&rt), ["t-8"], "{size:?}");
        assert_eq!(times(&rt, "Fiber"), 0, "{size:?}");
        let asked = fake.asked();
        let closed: Vec<_> = asked
            .iter()
            .filter(|u| u.contains("state=closed"))
            .collect();
        assert!(!closed.is_empty(), "{size:?}");
        assert!(
            closed.iter().all(|u| u.ends_with("&repo=a/fiber")),
            "{closed:?}"
        );
    }
}

#[test]
fn done_reads_the_chosen_repository_and_a_repository_of_a_closed_page_stays() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/tickets",
        page(&[(10, "a/fiber", "ready"), (11, "a/yard", "ready")], None),
    );
    fake.serve(CLOSED, page(&[(9, "a/extra", "done")], None));
    fake.serve(
        "/api/tickets?state=closed&repo=a/yard",
        page(&[(8, "a/yard", "done")], Some("t-8")),
    );
    fake.serve(
        "/api/tickets?state=closed&repo=a/yard&before=t-8",
        page(&[(3, "a/yard", "done")], None),
    );
    let mut rt = listed_on(&fake, kept(KEPT), MAC);
    assert!(!has(&rt, "tickets-repo-a/extra"));
    click(&mut rt, "tickets-tab-done");
    until(&mut rt, done_read);
    assert_eq!(rows(&rt), ["t-9"]);
    assert!(has(&rt, "tickets-repo-a/extra"));
    assert_line(&rt, MAC, "3 tickets");

    click(&mut rt, "tickets-repo-a/yard");
    until(&mut rt, |st| {
        done_read(st) && drawn(st).is_some_and(|t| t.next_before.is_none())
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-3", "t-8"]);
    assert_line(&rt, MAC, "3 tickets");
    // No ticket of a/extra is held now, and it is still a choice; pressed, it stays.
    fake.serve("/api/tickets?state=closed&repo=a/extra", page(&[], None));
    click(&mut rt, "tickets-repo-a/extra");
    until(&mut rt, done_read);
    rt.frame(1.0 / 60.0);
    assert!(selected(&rt, "a/extra"));
    assert!(rows(&rt).is_empty());
    assert_line(&rt, MAC, "0 tickets");
    assert!(fake.asked().iter().all(|url| !url.ends_with("&before=t-9")));
}

#[test]
fn a_closed_page_of_the_earlier_choice_that_lands_late_is_not_drawn() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/tickets",
        page(&[(10, "a/fiber", "ready"), (11, "a/yard", "ready")], None),
    );
    fake.serve(CLOSED, page(&[], None));
    fake.serve(
        "/api/tickets?state=closed&repo=a/yard",
        page(&[(8, "a/yard", "done")], None),
    );
    let mut rt = listed_on(&fake, kept(KEPT), MAC);
    click(&mut rt, "tickets-tab-done");
    until(&mut rt, done_read);
    fake.hold_next_read(
        "/api/tickets?state=closed&repo=a/fiber",
        page(&[(7, "a/fiber", "done")], Some("t-7")),
    );
    click(&mut rt, "tickets-repo-a/fiber");
    let watch = Arc::clone(&fake);
    until(&mut rt, move |_| {
        watch
            .asked()
            .iter()
            .any(|url| url.ends_with("&repo=a/fiber"))
    });
    click(&mut rt, "tickets-repo-a/yard");
    until(&mut rt, done_read);
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), ["t-8"]);
    let ran = read(&mut rt, |st| st.ran);
    fake.release_next_read();
    until(&mut rt, |st| st.ran > ran);
    assert_eq!(rows(&rt), ["t-8"]);
    let (ids, next) = read(&mut rt, |st| {
        let t = drawn(st).unwrap();
        let ids: Vec<String> = t.closed.iter().map(|x| x.id.clone()).collect();
        (ids, t.next_before.clone())
    });
    assert_eq!((ids, next), (vec!["t-8".to_owned()], None));
}
