use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use crate::client::{Fetch, Method};
use crate::fixtures::Fake;
use crate::fixtures::inbox::INBOX;
use crate::ui::State;
use crate::ui::home;
use crate::ui::recent;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, click, has, home_settled, kept, rect, runtime, texts, until,
};

const TAKEN: &str = r#"{"ok":true,"text":"Marked 4 threads read","marked":4}"#;
const NONE_UNREAD: &str = r#"{"needs":[],"unread":[]}"#;
const BUTTON: &str = "recent-mark-all-read";

/// Recent on Unread over the console's fixtures.
fn inbox(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    if size.0 >= 900.0 {
        until(&mut rt, |st| st.depth() > 1);
    }
    rt.update(|st, _| recent::open(st));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "recent-filter-unread");
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    rt
}

/// The writes of `POST /api/seen` sent: each one's method, query and body.
fn sent(fake: &Fake) -> Vec<(Method, String, Value)> {
    fake.written()
        .into_iter()
        .filter_map(|(method, url, body)| {
            let (_, query) = url.split_once("/api/seen?")?;
            Some((
                method,
                query.to_owned(),
                serde_json::from_slice(&body).unwrap(),
            ))
        })
        .collect()
}

fn landed(rt: &mut Runtime<State>) {
    until(rt, |st| !st.dismissals.reading_all && home::settled(st));
    rt.frame(1.0 / 60.0);
}

fn rows(rt: &Runtime<State>) -> Vec<bool> {
    ["unread-50", "unread-30", "unread-10", "unread-80"]
        .iter()
        .map(|key| has(rt, key))
        .collect()
}

/// The texts of the Needs you filter, as drawn, leaving Unread on screen.
fn owed(rt: &mut Runtime<State>) -> Vec<String> {
    click(rt, "recent-filter-needs");
    rt.frame(1.0 / 60.0);
    let shown = texts(rt);
    click(rt, "recent-filter-unread");
    rt.frame(1.0 / 60.0);
    shown
}

#[test]
fn the_press_sends_one_write_and_empties_the_list_and_leaves_needs_you() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, TAKEN);
        let mut rt = inbox(&fake, size);
        assert_eq!(rows(&rt), [true; 4]);
        let before = owed(&mut rt);
        assert!(before.len() > 1, "{before:?}");
        assert!(!has(&rt, "needs-select"));
        fake.after_write("POST /api/seen?in=inbox", "/api/inbox", NONE_UNREAD);
        click(&mut rt, BUTTON);
        landed(&mut rt);
        assert_eq!(
            sent(&fake),
            [(
                Method::Json,
                "in=inbox".to_owned(),
                json!({"through": 86, "mark": 0})
            )]
        );
        assert_eq!(rows(&rt), [false; 4], "{:?}", texts(&rt));
        assert!(has(&rt, "all-read") && !has(&rt, BUTTON));
        // From its pill on: the Unread pill before it loses its number.
        let from_pill = |seen: &[String]| {
            let at = seen
                .iter()
                .position(|t| t == "Needs you")
                .expect("the pill");
            seen[at..].to_vec()
        };
        assert_eq!(
            from_pill(&owed(&mut rt)),
            from_pill(&before),
            "Needs you is unchanged"
        );
        click(&mut rt, "recent-filter-needs");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, BUTTON));
    }
}

#[test]
fn the_rows_go_when_the_console_takes_the_write_and_a_second_press_sends_nothing() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, TAKEN);
    let mut rt = inbox(&fake, PHONE);
    fake.after_write("POST /api/seen?in=inbox", "/api/inbox", NONE_UNREAD);
    fake.hold_writes();
    click(&mut rt, BUTTON);
    until(&mut rt, |_| sent(&fake).len() == 1);
    assert_eq!(rows(&rt), [true; 4], "the rows wait for the console");
    click(&mut rt, BUTTON);
    rt.frame(1.0 / 60.0);
    // The read after the write is held, so the rows go by the write's answer alone.
    fake.hold_reads("/api/inbox");
    fake.release_writes();
    until(&mut rt, |st| !st.dismissals.reading_all);
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), [false; 4], "{:?}", texts(&rt));
    fake.release_reads();
    landed(&mut rt);
    assert_eq!(sent(&fake).len(), 1, "the second press sent nothing");
}

#[test]
fn a_thread_that_got_a_later_post_while_the_write_was_out_stays() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, TAKEN);
    let mut rt = inbox(&fake, PHONE);
    let mut later: Value = serde_json::from_str(INBOX).unwrap();
    later["unread"][0]["last_id"] = 90.into();
    fake.hold_writes();
    click(&mut rt, BUTTON);
    until(&mut rt, |_| sent(&fake).len() == 1);
    fake.serve("/api/inbox", later.to_string());
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home::settled);
    // The read after the write is held: what stays is what the write's answer left.
    fake.hold_reads("/api/inbox");
    fake.release_writes();
    until(&mut rt, |st| !st.dismissals.reading_all);
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), [true, false, false, false], "{:?}", texts(&rt));
    fake.release_reads();
}

#[test]
fn a_taken_write_draws_alls_covered_rows_as_read_before_recent_reads_again() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(200, TAKEN);
    let mut page: Value =
        serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
    // 13 is covered; 11 has a later post. 50 and 12 are marked, and the write does not say
    // whether it cleared a mark: another client may have marked 50 again since the Inbox's read.
    page["topics"][0]["id"] = 50.into();
    for (row, marked) in [(0, true), (1, false), (2, true), (3, false)] {
        page["topics"][row]["unread"] = true.into();
        page["topics"][row]["marked"] = marked.into();
    }
    page["topics"][3]["last_id"] = 90.into();
    fake.serve("/api/recent", page.to_string());
    let mut rt = inbox(&fake, PHONE);
    click(&mut rt, "recent-filter-all");
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    let dots =
        |rt: &Runtime<State>| [50, 13, 12, 11].map(|id| has(rt, &format!("recent-unread-{id}")));
    assert_eq!(dots(&rt), [true; 4], "{:?}", texts(&rt));
    fake.hold_reads("/api/recent");
    click(&mut rt, BUTTON);
    until(&mut rt, |st| !st.dismissals.reading_all);
    rt.frame(1.0 / 60.0);
    assert_eq!(dots(&rt), [true, false, true, true], "{:?}", texts(&rt));
    fake.release_reads();
}

#[test]
fn a_failed_write_keeps_the_rows_and_says_why_until_the_next_press() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(500, r#"{"ok":false,"error":"the store is busy"}"#);
    let mut rt = inbox(&fake, PHONE);
    click(&mut rt, BUTTON);
    landed(&mut rt);
    assert_eq!(rows(&rt), [true; 4], "{:?}", texts(&rt));
    assert!(
        has(&rt, "recent-read-all-line")
            && texts(&rt).iter().any(|t| t.contains("the store is busy")),
        "{:?}",
        texts(&rt)
    );
    fake.answer_writes(200, TAKEN);
    fake.after_write("POST /api/seen?in=inbox", "/api/inbox", NONE_UNREAD);
    click(&mut rt, BUTTON);
    landed(&mut rt);
    assert_eq!(sent(&fake).len(), 2);
    assert!(!has(&rt, "recent-read-all-line"));
    assert_eq!(rows(&rt), [false; 4]);
}

#[test]
fn an_empty_list_has_no_control_and_the_iphones_is_44_points_tall() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/inbox", NONE_UNREAD);
        let rt = inbox(&fake, size);
        assert!(
            has(&rt, "all-read") && !has(&rt, BUTTON),
            "{:?}",
            texts(&rt)
        );
    }
    let fake = Arc::new(Fake::console());
    let rt = inbox(&fake, PHONE);
    let [x, _, w, h] = rect(&rt, BUTTON);
    assert!(h >= 44.0, "{h}");
    assert!(x + w > PHONE.0 - 24.0, "at the right: {x} + {w}");
    assert!(texts(&rt).contains(&"Mark all read".to_owned()));
}
