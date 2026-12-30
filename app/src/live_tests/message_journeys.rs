//! Real-daemon app journeys for saved words, files, old conversations and notification links.

use super::*;
use crate::client::{files, push};
use crate::ui_tests::{element, press, tap};
use rune::Key;

fn type_in(app: &mut Runtime<State>, key: &str, text: &str) {
    tap(app, key);
    press(app, Key::Text(text.into()));
}

fn open_thread(app: &mut Runtime<State>, live: &Live, id: u64) {
    let origin = live.origin.clone();
    app.update(move |st, _| ui::thread::open(st, origin, id, "Journey".into()));
    redrawn(app, "the thread", |rt| has(rt, &format!("acts-{id}")));
}

#[test]
fn search_finds_and_opens_an_old_thread() {
    built(); // Build/setup time is reported by Cargo, not charged to the journey.
    let start = Instant::now();
    let live = Live::start("search journey");
    let slug = live.work("Search journey");
    let id = live.thread(&slug, "A distinctive persimmon conversation");
    live.note(id, "A message worth finding later");
    // More than both the normal (20) and Started (30) first-page sizes.
    for n in 0..31 {
        live.thread(&slug, &format!("A newer conversation {n}"));
    }
    let first = topics::get(&*live.http, &live.origin, &Channel::Work(slug), None).unwrap();
    assert!(
        !first.topics.iter().any(|t| t.id == id),
        "the target must be older than the first page"
    );
    let mut app = live.app(PHONE);
    tap(&mut app, "bar-search");
    app.frame(1.0 / 60.0);
    press(&mut app, Key::Text("persimmon".into()));
    app.frame(ui::search::QUIET + 0.1);
    let result = format!("result-{id}");
    redrawn(&mut app, "the old search result", |rt| has(rt, &result));
    tap(&mut app, &result);
    redrawn(&mut app, "the old conversation", |rt| {
        has(rt, "thread-bar") && shows(rt, "A message worth finding later")
    });
    eprintln!("old-thread search journey: {:?}", start.elapsed());
}

#[test]
fn edited_words_and_attachment_survive_and_a_refused_send_stays_unsent() {
    built();
    let start = Instant::now();
    let live = Live::start("message journey");
    let slug = live.work("Message journey");
    let original = "The preliminary wording";
    let revised = "The wording worth keeping";
    let id = live.thread(&slug, original);
    let mut app = live.app(MAC);
    open_thread(&mut app, &live, id);

    let [x, y, w, h] = element(&app, &format!("acts-{id}")).unwrap().visible;
    app.secondary_down(x + w / 2.0, y + h / 2.0);
    app.secondary_up(x + w / 2.0, y + h / 2.0);
    app.frame(1.0 / 60.0);
    tap(&mut app, "menu-edit");
    redrawn(&mut app, "the edit box", |rt| has(rt, "editing"));
    tap(&mut app, "reply");
    press(&mut app, Key::End);
    for _ in original.chars() {
        press(&mut app, Key::Backspace);
    }
    press(&mut app, Key::Text(revised.into()));
    tap(&mut app, "send");
    redrawn(&mut app, "the saved edit", |rt| {
        has(rt, &format!("edited-{id}")) && !has(rt, "editing")
    });
    let saved = thread::get(&*live.http, &live.origin, id).unwrap();
    assert_eq!(saved.posts[0].text, revised);
    assert!(saved.posts[0].edited);
    assert!(shows(&app, revised));

    let bytes = b"A file worth keeping.\nSame bytes: caf\xc3\xa9\n";
    let path = live.dir.join("journey.txt");
    std::fs::write(&path, bytes).unwrap();
    let [x, y, w, h] = element(&app, "reply").unwrap().visible;
    app.drop_files(vec![path], Some((x + w / 2.0, y + h / 2.0)));
    redrawn(&mut app, "the attached file chip", |rt| has(rt, "chip-0"));
    type_in(&mut app, "reply", "Here is the unchanged file");
    tap(&mut app, "send");
    redrawn(&mut app, "the sent attachment", |rt| {
        shows(rt, "journey.txt") && !has(rt, "chip-0")
    });
    let saved = thread::get(&*live.http, &live.origin, id).unwrap();
    let sent = saved.posts.last().unwrap();
    assert_eq!(sent.text, "Here is the unchanged file");
    assert_eq!(sent.files.len(), 1);
    let file = sent.files[0].id;
    assert_eq!(
        files::text(&*live.http, &live.origin, file)
            .unwrap()
            .as_bytes(),
        bytes
    );
    tap(&mut app, &format!("file-{file}"));
    redrawn(&mut app, "the opened attachment", |rt| {
        has(rt, "file-text") && shows(rt, "A file worth keeping.")
    });
    tap(&mut app, "back");
    redrawn(&mut app, "the thread again", |rt| has(rt, "reply"));

    // A real 401, not a fabricated client answer. Keep an independent signed-in reader to
    // check that neither the server nor the app presents the refused draft as a post.
    let reader = Http::new();
    reader.set_token(&live.origin, Some(live.session.clone()));
    live.http
        .set_token(&live.origin, Some("invalid-session".into()));
    type_in(&mut app, "reply", "This send must remain a draft");
    tap(&mut app, "send");
    redrawn(&mut app, "the sign-in refusal", |rt| {
        has(rt, "signin-cancel")
    });
    tap(&mut app, "signin-cancel");
    redrawn(&mut app, "the unsent error", |rt| has(rt, "send-error"));
    assert!(shows(&app, "This send must remain a draft"));
    // It occurs in the editable box only, never in a sent post.
    assert_eq!(
        texts(&app)
            .iter()
            .filter(|t| t.contains("This send must remain a draft"))
            .count(),
        1
    );
    assert_eq!(
        thread::get(&reader, &live.origin, id).unwrap().posts,
        saved.posts
    );
    eprintln!("edit, file and refused-send journey: {:?}", start.elapsed());
}

#[test]
fn a_posts_notification_opens_its_thread() {
    built();
    let start = Instant::now();
    let live = Live::start("notification journey");
    let device = push::subscribe(
        &*live.http,
        &live.origin,
        "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        "Journey phone",
        None,
    )
    .unwrap()
    .unwrap();
    let settings = push::get(&*live.http, &live.origin).unwrap();
    assert_eq!(settings.app_off, None, "the test Apple key must load");
    // A saved registration returned by the real app client, as on a later launch.
    let mut prefs = kept(&live.origin);
    prefs
        .set("push-devices", &vec![(live.origin.clone(), device)])
        .unwrap();
    let mut phone = crate::ui_tests::device(PHONE, Profile::None);
    phone.now = now;
    let mut app = headless(ui::app(live.http.clone(), prefs, phone), PHONE);
    app.frame(0.0);
    app.update(|st, _| home::refresh(st));
    until(&mut app, home_settled);
    let id = live.ask("A notification needs your answer");
    let capture = live.dir.join("push.jsonl");
    let waiting = Instant::now();
    let payload = loop {
        let captured = std::fs::read_to_string(&capture).unwrap_or_default();
        if let Some(payload) = captured
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|p| p["thread"].as_str() == Some(&id.to_string()))
        {
            break payload;
        }
        assert!(
            waiting.elapsed() < Duration::from_secs(10),
            "no notification for the new post: {captured}; daemon: {}",
            std::fs::read_to_string(live.dir.join("yardd.err")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(payload["device"], device.to_string());
    crate::platform::notify::click(&[
        ("thread", payload["thread"].as_str().unwrap()),
        ("device", payload["device"].as_str().unwrap()),
    ]);
    redrawn(&mut app, "the notification's thread", |rt| {
        has(rt, "thread-bar")
            && has(rt, &format!("acts-{id}"))
            && shows(rt, "A notification needs your answer")
    });
    eprintln!("notification-link journey: {:?}", start.elapsed());
}
