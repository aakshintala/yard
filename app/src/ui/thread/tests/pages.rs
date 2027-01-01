//! A posted page in a thread, above a question's buttons and full screen (`thread/pages.rs`).

use rune::rune_a11y::Action;
use serde_json::{Value, json};

use super::*;
use crate::ui_tests::{click, hold_chips};

/// Tall enough that the last posts and the reply box are all in sight.
const TALL: (f32, f32) = (1100.0, 2600.0);

/// Filled at 3 December 2026, 10:40 UTC. The bars differ by less than the chart can tell apart.
const PAGE: &str = r#"{"v":1,"title":"Weekly spend","note":null,"filled_at":1796294400000,"parts":[
{"type":"stats","items":[{"label":"Spent","value":12.5,"hint":null,"format":"money"}]},
{"type":"bar_chart","id":"close","label":"Runs","bars":[{"name":"a","value":100000000},{"name":"b","value":100000001}]},
{"type":"stats","error":"query returned no rows"},
{"type":"markdown","text":"Read [the notes](https://example.com/notes?week=48)"},
{"type":"graph","id":"flow","nodes":[{"id":"a","title":"Build"},{"id":"b","title":"Review"}],"edges":[{"from":"a","to":"b"}]}
]}"#;

const PLAIN: &str = "Weekly spend\n\nSpent: $12.50, in the plain form";

/// Thread 10 with a page on message 16 and on question 18; `on` is false with pages turned off.
fn posted(on: bool) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    offer(&fake, on);
    for post in [16, 18] {
        fake.serve(&format!("/api/posts/{post}/page"), PAGE.to_owned());
    }
    fake
}

/// What thread 10's next read says, with pages turned on or off.
fn offer(fake: &Fake, on: bool) {
    let mut v: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    for p in v["posts"].as_array_mut().unwrap() {
        if p["id"] == 16 {
            p["text"] = json!(format!("The week in figures.\n\n{PLAIN}"));
        } else if p["id"] == 18 {
            let context = p["question"]["context"].as_array_mut().unwrap();
            context.push(json!(PLAIN));
        } else {
            continue;
        }
        p["page"] = json!(on);
        p["page_text"] = if on { json!(PLAIN) } else { Value::Null };
    }
    fake.serve("/api/topics/10", v.to_string());
}

fn drawn(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, 10);
    until(&mut rt, |st| st.posted.holds(16) && st.posted.holds(18));
    frames(&mut rt);
    rt
}

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn count(rt: &Runtime<State>, words: &str) -> usize {
    texts(rt).iter().filter(|t| t.contains(words)).count()
}

fn chips(rt: &Runtime<State>) -> Vec<String> {
    hold_chips(&rt.elements())
}

fn page_reads(fake: &Fake) -> usize {
    let asked = fake.asked();
    asked.iter().filter(|url| url.ends_with("/page")).count()
}

#[test]
fn a_page_is_drawn_under_its_message_and_above_a_questions_buttons() {
    let fake = posted(true);
    let mut rt = drawn(&fake, TALL);
    assert_eq!(count(&rt, "in the plain form"), 0, "{:?}", texts(&rt));
    assert_eq!(count(&rt, "$12.50"), 2);
    assert_eq!(count(&rt, "Weekly spend"), 2);
    assert_eq!(count(&rt, "Switchyard · Figures from 3 Dec 10:40"), 1);
    assert_eq!(count(&rt, "Design · Figures from 3 Dec 10:40"), 1);
    // A part that cannot be drawn says so in its place, and the parts after it are drawn.
    assert_eq!(count(&rt, "These figures are too close together"), 2);
    assert_eq!(count(&rt, "query returned no rows"), 2);
    assert_eq!(count(&rt, "Read the notes"), 2);
    let (words, page) = (rect(&rt, "body-16"), rect(&rt, "page-16"));
    assert!(page[1] >= words[1] + words[3], "{words:?} {page:?}");
    let (page, card, pick) = (
        rect(&rt, "page-18"),
        rect(&rt, "question-18"),
        rect(&rt, "pick-18-A"),
    );
    assert!(page[1] > card[1] && page[1] + page[3] <= pick[1]);
    compare(&mut rt, "posted-pages");

    // The card still answers as it did.
    click(&mut rt, "pick-18-B");
    click(&mut rt, "send-answer-18");
    let answer = || {
        let written = fake.written().into_iter();
        written
            .map(|(_, url, body)| (url, body))
            .find(|(url, _)| url.ends_with("/api/questions/18/answer"))
    };
    until(&mut rt, |_| answer().is_some());
    let (_, body) = answer().unwrap();
    let sent: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(sent["option"], "B");
}

#[test]
fn a_page_opens_full_screen_and_asking_about_a_part_only_drafts() {
    let fake = posted(true);
    let mut rt = drawn(&fake, TALL);
    rt.update(|st, _| draft(st, 10).text = "Before".into());
    click(&mut rt, "page-full-16");
    frames(&mut rt);
    assert_eq!(rect(&rt, "page-whole"), [0.0, 0.0, TALL.0, TALL.1]);
    // Rasterization of obscured text differs between Linux and the Mac.
    let drawing = if cfg!(target_os = "linux") {
        "posted-page-full-linux"
    } else {
        "posted-page-full"
    };
    compare(&mut rt, drawing);
    click(&mut rt, "page-close");
    frames(&mut rt);
    assert!(!has(&rt, "page-whole") && has(&rt, "page-16"));

    // A diagram opens over the page, and closing it goes back to the page.
    click(&mut rt, "page-full-16");
    click(&mut rt, "page-16.4.diagram");
    assert!(has(&rt, "diagram.full"));
    click(&mut rt, "diagram.close");
    frames(&mut rt);
    assert!(!has(&rt, "diagram.full") && has(&rt, "page-whole"));

    for part in 0..5 {
        assert!(has(&rt, &format!("ask.page-16.{part}")), "part {part}");
    }
    click(&mut rt, "ask.page-16.1");
    frames(&mut rt);
    assert!(!has(&rt, "page-whole"));
    assert_eq!(
        draft_text(&mut rt),
        "Before\n\nAbout the chart “Runs” in “Weekly spend”: "
    );
    assert!(
        fake.written()
            .iter()
            .all(|(_, url, _)| !url.contains("/reply"))
    );
}

/// A post's page is drawn in the thread and full screen from one state, apart from other posts'.
#[test]
fn a_bar_pressed_on_a_post_filters_it_there_and_full_screen() {
    let fake = posted(true);
    let page = json!({"v": 1, "title": "Weekly spend", "filled_at": 1_796_294_400_000_i64,
    "data": {"runs": {"columns": ["day", "usd"], "rows": [["Wed", 100], ["Thu", 23]]}},
    "parts": [
        {"type": "bar_chart", "id": "days", "label": "By day", "of": "runs", "by": "day",
            "sum": "usd"},
        {"type": "stats", "items": [
            {"label": "Spent", "value": {"of": "runs", "sum": "usd"}}]},
    ]});
    for post in [16, 18] {
        fake.serve(&format!("/api/posts/{post}/page"), page.to_string());
    }
    let mut rt = drawn(&fake, TALL);
    assert_eq!(count(&rt, "123"), 2, "{:?}", texts(&rt));
    click(&mut rt, "page-16.0.mark.1");
    frames(&mut rt);
    assert_eq!((chips(&rt), count(&rt, "123")), (vec!["Thu".to_owned()], 1));

    click(&mut rt, "page-full-16");
    frames(&mut rt);
    assert!(has(&rt, "page-whole") && has(&rt, "page-16.hold.0"));
    click(&mut rt, "page-16.0.mark.0");
    frames(&mut rt);
    assert_eq!(chips(&rt), ["Wed"]);
    click(&mut rt, "page-close");
    frames(&mut rt);
    assert_eq!((chips(&rt), count(&rt, "123")), (vec!["Wed".to_owned()], 1));
    click(&mut rt, "page-16.show-all");
    frames(&mut rt);
    assert_eq!((chips(&rt), count(&rt, "123")), (vec![], 2));
}

#[test]
fn a_pages_link_shows_its_whole_address_and_opens_only_when_told() {
    let fake = posted(true);
    let mut rt = drawn(&fake, TALL);
    click(&mut rt, "page-full-16");
    frames(&mut rt);
    let link = |rt: &mut Runtime<State>| {
        let pressed = rt.accessibility_action_by_role("link", "the notes", Action::Click, None);
        assert_eq!(pressed, Ok(true));
        frames(rt);
    };
    link(&mut rt);
    let address = "https://example.com/notes?week=48";
    assert_eq!(count(&rt, address), 1);
    assert!(rt.take_url_requests().is_empty());
    press(&mut rt, Key::Escape);
    frames(&mut rt);
    assert!(!has(&rt, "page-link-open") && has(&rt, "page-whole"));
    assert!(rt.take_url_requests().is_empty());
    link(&mut rt);
    click(&mut rt, "page-link-open");
    assert_eq!(rt.take_url_requests(), [address]);
}

#[test]
fn turning_pages_off_closes_what_a_page_has_over_the_window() {
    let fake = posted(true);
    let mut rt = drawn(&fake, TALL);
    let turn = |rt: &mut Runtime<State>, on: bool| {
        offer(&fake, on);
        rt.update(|st, _| refresh(st, 10));
        until(rt, |st| {
            shown(st).is_some_and(|t| {
                let Read::Ready(thread) = &t.read else {
                    return false;
                };
                t.idle() && thread.posts.iter().any(|p| p.page) == on
            })
        });
        frames(rt);
    };
    for (press, over) in [
        ("page-full-16", "page-whole"),
        ("page-16.4.diagram", "diagram.full"),
        ("the notes", "page-link-open"),
    ] {
        if press == "the notes" {
            // Both posts show the link in the thread; over the window there is only one.
            click(&mut rt, "page-full-16");
            frames(&mut rt);
            let pressed = rt.accessibility_action_by_role("link", press, Action::Click, None);
            assert_eq!(pressed, Ok(true));
        } else {
            click(&mut rt, press);
        }
        frames(&mut rt);
        assert!(has(&rt, over), "{over}");
        turn(&mut rt, false);
        assert!(!has(&rt, over), "{over} stayed with pages off");
        assert_eq!(count(&rt, "$12.50, in the plain form"), 2);
        // Back on, the page is under its message again and nothing opens by itself.
        turn(&mut rt, true);
        assert!(has(&rt, "page-16") && !has(&rt, over), "{over} came back");
    }
}

#[test]
fn phone_draws_posted_pages_without_the_plain_form() {
    let fake = posted(true);
    let rt = drawn(&fake, PHONE);
    assert_eq!(count(&rt, "in the plain form"), 0);
    assert!(has(&rt, "page-16") && has(&rt, "page-18"));
    assert_eq!(page_reads(&fake), 2);
}

#[test]
fn phone_pages_and_overlays_fit_the_safe_area_in_both_themes() {
    for dark in [false, true] {
        let fake = posted(true);
        let mut rt = drawn(&fake, PHONE);
        rt.set_safe_area([44.0, 0.0, 34.0, 0.0]);
        rt.set_system_dark(dark);
        frames(&mut rt);
        let shot = |rt: &mut Runtime<State>, name: &str| {
            if let Some(dir) = crate::shots::dir() {
                crate::shots::write(
                    rt,
                    &dir,
                    &format!("phone-{name}-{}", if dark { "dark" } else { "light" }),
                );
            }
        };
        rt.update(|_, tx| tx.scroll_into_view("page-full-16"));
        frames(&mut rt);
        shot(&mut rt, "thread");
        rt.update(|_, tx| tx.scroll_into_view("page-18"));
        frames(&mut rt);
        shot(&mut rt, "question");
        rt.update(|_, tx| tx.scroll_into_view("page-full-16"));
        frames(&mut rt);
        click(&mut rt, "page-full-16");
        frames(&mut rt);
        let close = rect(&rt, "page-close");
        assert!(close[1] >= 44.0 && close[0] + close[2] <= PHONE.0);
        shot(&mut rt, "full");
        rt.update(|_, tx| tx.scroll_into_view("ask.page-16.4"));
        frames(&mut rt);
        let last = element(&rt, "ask.page-16.4").unwrap();
        assert!(last.visible[3] >= last.rect[3] - 0.5);
        assert!(last.visible[1] + last.visible[3] <= PHONE.1 - 34.0 + 0.5);
        rt.update(|_, tx| tx.scroll_into_view("page-16.4.diagram"));
        frames(&mut rt);
        click(&mut rt, "page-16.4.diagram");
        frames(&mut rt);
        let close = rect(&rt, "diagram.close");
        assert!(close[1] >= 44.0 && close[0] + close[2] <= PHONE.0);
        let canvas = rect(&rt, "diagram.canvas");
        assert!(canvas[1] + canvas[3] <= PHONE.1 - 34.0 + 0.5);
        shot(&mut rt, "diagram");
        click(&mut rt, "diagram.close");
        rt.update(|_, tx| tx.scroll_into_view("page-16.3"));
        frames(&mut rt);
        assert_eq!(
            rt.accessibility_action_by_role("link", "the notes", Action::Click, None),
            Ok(true)
        );
        frames(&mut rt);
        assert!(has(&rt, "page-link-address"));
        shot(&mut rt, "link");
    }
}

#[test]
fn the_plain_form_stays_with_pages_off_and_when_no_page_can_be_read() {
    for size in [PHONE, TALL] {
        let on = false;
        let fake = posted(on);
        let mut rt = opened(&fake, size, 10);
        frames(&mut rt);
        assert_eq!(count(&rt, "in the plain form"), 2, "{on} {size:?}");
        assert!(!has(&rt, "page-16") && !has(&rt, "page-18"));
        assert_eq!(page_reads(&fake), 0);
    }
    // One page of a later version, the other not there.
    let fake = posted(true);
    fake.serve("/api/posts/18/page", r#"{"v":9}"#.to_owned());
    fake.fail_reads("/api/posts/16/page", Some(404));
    let mut rt = opened(&fake, PHONE, 10);
    until(&mut rt, |_| page_reads(&fake) >= 2);
    frames(&mut rt);
    assert_eq!(count(&rt, "in the plain form"), 2);
}
