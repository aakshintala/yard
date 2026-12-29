//! The line naming a thread's ticket, on every surface that draws it, at the Mac and phone widths.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::channel::Read;
use super::{Screen, State, home, thread};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, NOW, PHONE, compare, has, home_settled, kept, read, runtime, tap, texts, until,
};

const EVAL: &str = "/api/topics?work=eval&state=any&order=started";
const TITLE: &str = "Panes keep their names when the window is split, moved or restored";
const WIDTHS: [((f32, f32), &str); 2] = [(MAC, "mac"), (PHONE, "phone")];

fn named(title: &str) -> String {
    format!("About t-844: {title}")
}

fn ticketed(mut row: Value, title: &str) -> Value {
    row["ticket"] = "t-844".into();
    row["ticket_title"] = title.into();
    row
}

/// Thread 500: a root about no ticket yet.
fn thread_body() -> Value {
    let mut body: Value = serde_json::from_str(include_str!(
        "../../../yard/console/fixtures/threads/10.json"
    ))
    .unwrap();
    body["id"] = 500.into();
    body["ticket"] = Value::Null;
    body["ticket_title"] = Value::Null;
    // Only the root, so the thread's first block is on screen.
    body["posts"].as_array_mut().unwrap().truncate(1);
    body
}

fn open_thread(body: Value, size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", body.to_string());
    thread::tests::opened(&fake, size, 500)
}

fn row(id: u64) -> Value {
    let page: Value = serde_json::from_str(crate::fixtures::topics::THREADS).unwrap();
    let mut row = page["topics"][0].clone();
    row["id"] = id.into();
    row["title"] = format!("Thread {id}").into();
    row["root_text"] = "Headless screenshot for this finding.".into();
    row["root_more"] = false.into();
    // Read already: an unread entry with no reply is read after a second on screen, which is
    // as long as `compare` draws, so the pill would be in the drawing only some of the time.
    row["unread"] = false.into();
    row["ticket"] = Value::Null;
    row["ticket_title"] = Value::Null;
    row
}

fn serve_eval(fake: &Fake, rows: Vec<Value>) {
    let body = json!({ "topics": rows }).to_string();
    fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
}

/// The eval channel: thread 500 about ticket t-844, thread 501 about none.
fn open_channel(size: (f32, f32), title: &str) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    serve_eval(&fake, vec![ticketed(row(500), title), row(501)]);
    super::channel::tests::opened(&fake, size, "channel-eval")
}

/// Inbox, with Unread thread 50 about ticket t-844 and thread 30 about none.
fn open_inbox(size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"][0] = ticketed(inbox["unread"][0].clone(), TITLE);
    fake.serve("/api/inbox", inbox.to_string());
    let mut rt = runtime(&fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| crate::ui::recent::open(st));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(&mut rt, "recent-filter-unread");
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    rt
}

fn on_ticket(st: &State) -> bool {
    matches!(st.top(), Screen::Ticket(t) if t.id == "t-844")
}

#[test]
fn an_open_thread_names_its_ticket_and_the_line_opens_it() {
    for (size, width) in WIDTHS {
        let mut rt = open_thread(ticketed(thread_body(), TITLE), size);
        assert!(texts(&rt).contains(&named(TITLE)), "{:?}", texts(&rt));
        compare(&mut rt, &format!("about-thread-{width}"));
        tap(&mut rt, "thread-about");
        until(&mut rt, on_ticket);
    }
}

#[test]
fn a_thread_with_no_ticket_or_an_unread_one_looks_as_before() {
    for (size, _) in WIDTHS {
        let rt = open_thread(thread_body(), size);
        assert!(!has(&rt, "thread-about"), "{:?}", texts(&rt));

        let mut body = thread_body();
        body["ticket"] = "t-844".into();
        let mut rt = open_thread(body, size);
        assert!(texts(&rt).contains(&"About t-844.".to_owned()));
        tap(&mut rt, "thread-about");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))));
    }
}

#[test]
fn a_channel_entry_names_its_ticket_and_the_line_opens_it() {
    for (size, width) in WIDTHS {
        let mut rt = open_channel(size, TITLE);
        assert!(texts(&rt).contains(&named(TITLE)), "{:?}", texts(&rt));
        assert!(has(&rt, "entry-501") && !has(&rt, "about-501"));
        compare(&mut rt, &format!("about-channel-{width}"));
        tap(&mut rt, "about-500");
        until(&mut rt, on_ticket);
        assert!(
            read(&mut rt, |st| !st
                .open()
                .any(|s| matches!(s, Screen::Thread(_)))),
            "the press does not open the thread as well"
        );
    }
}

#[test]
fn a_renamed_ticket_shows_its_new_title() {
    for (size, _) in WIDTHS {
        for title in ["Panes forget their names", "Panes keep their names"] {
            let rt = open_channel(size, title);
            assert!(texts(&rt).contains(&named(title)), "{:?}", texts(&rt));
        }
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/topics/500",
            ticketed(thread_body(), "Panes forget their names").to_string(),
        );
        let mut rt = thread::tests::opened(&fake, size, 500);
        fake.serve(
            "/api/topics/500",
            ticketed(thread_body(), "Panes keep their names").to_string(),
        );
        rt.update(|st, _| thread::open(st, KEPT.into(), 500, "Opened".into()));
        let new = named("Panes keep their names");
        let start = std::time::Instant::now();
        while !texts(&rt).contains(&new) {
            assert!(start.elapsed().as_secs() < 10, "{:?}", texts(&rt));
            rt.frame(1.0 / 60.0);
        }
    }
}

#[test]
fn a_direct_entry_names_its_ticket_and_the_line_opens_it() {
    for (size, _) in WIDTHS {
        let fake = Arc::new(Fake::console());
        let mut page: Value = serde_json::from_str(include_str!(
            "../../../yard/console/fixtures/direct/coordinator.json"
        ))
        .unwrap();
        let topics = page["topics"].as_array_mut().unwrap();
        let mut split = ticketed(topics[0].clone(), TITLE);
        split["root_files"] = json!([]);
        split["id"] = 95.into();
        // Later than the standing topic's posts, so the page opens with it on screen.
        split["at"] = (NOW + 30 * 60_000).into();
        split["last_at"] = (NOW + 30 * 60_000).into();
        topics.push(split);
        fake.serve("/api/direct/coordinator", page.to_string());
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        tap(&mut rt, "role-coordinator");
        // The page scrolls to its foot once the standing topic's messages are read.
        until(&mut rt, |st| {
            st.open().any(|s| {
                matches!(s, Screen::Channel(c) if matches!(c.read, Read::Ready) && !c.messages.is_empty())
            })
        });
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "about-95"), "{:?}", texts(&rt));
        tap(&mut rt, "about-95");
        until(&mut rt, on_ticket);
    }
}

#[test]
fn recent_rows_name_their_tickets_and_still_open_the_thread() {
    for (size, width) in WIDTHS {
        // A Needs you question and an Unread thread, each about a ticket, then one of each not.
        let mut rt = open_inbox(size);
        crate::ui_tests::click(&mut rt, "recent-filter-needs");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "unread-about-1"));
        assert!(
            has(&rt, "unread-2") && !has(&rt, "unread-about-2"),
            "{:?}",
            texts(&rt)
        );
        let shown = texts(&rt);
        assert!(
            shown.contains(&"About t-49: Renamed panes".to_owned()),
            "{shown:?}"
        );
        crate::ui_tests::click(&mut rt, "recent-filter-unread");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "unread-about-50"));
        assert!(has(&rt, "unread-30") && !has(&rt, "unread-about-30"));
        let shown = texts(&rt);
        assert!(shown.contains(&named(TITLE)), "{shown:?}");
        compare(&mut rt, &format!("about-recent-{width}"));
        tap(&mut rt, "unread-about-50");
        rt.frame(1.0 / 60.0);
        assert!(
            read(&mut rt, |st| st
                .open()
                .any(|s| matches!(s, Screen::Thread(_)))),
            "the row opens the thread"
        );
    }
}

/// The unread pill the drawing is taken with must not change with the frames drawn after it.
#[test]
fn a_channel_opened_for_its_drawing_has_settled_its_unread_pill() {
    for (size, width) in WIDTHS {
        let mut rt = open_channel(size, TITLE);
        let opened = has(&rt, "new-replies");
        // Past the second an entry with no reply takes to be read.
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(opened, has(&rt, "new-replies"), "{width}: the pill changed");
    }
}
