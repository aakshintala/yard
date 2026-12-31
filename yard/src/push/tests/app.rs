//! Delivery to an open app's device: a waiting row where an Apple device
//! would get a request.

use super::apns::{TOKEN, app_bench, payload};
use super::*;

fn open_app(bench: &Bench) -> i64 {
    bench
        .store
        .add_app_notification_device(&"a".repeat(64), "laptop")
        .unwrap()
}

/// The words that waited since `after`, moving it on.
fn waited(bench: &Bench, device: i64, after: &mut i64) -> Vec<(String, String, Option<i64>)> {
    let page = bench
        .store
        .waiting_app_notifications(device, Some(*after))
        .unwrap();
    *after = page.last;
    page.rows
        .into_iter()
        .map(|row| (row.content.title, row.content.body, row.content.thread))
        .collect()
}

/// With no contact and no Apple setting an open app is still given each
/// notification, under the thread limit, the in-view skip, the switches and
/// subscription; a test passes them all. A rotate leaves the device.
#[test]
fn an_open_app_gets_a_row_under_every_sending_rule() {
    let mut bench = bench("open-app");
    bench.pusher.config.console.as_mut().unwrap().push_contact = None;
    let device = open_app(&bench);
    let mut after = 0;
    let root = bench.post("surveyor", OWNER, PostKind::Question, None, "Ship today?");
    assert!(bench.tick().is_empty());
    assert_eq!(
        waited(&bench, device, &mut after),
        [("surveyor".into(), "Ship today?".into(), Some(root))]
    );

    bench.owner_writes(root);
    bench.tag(Some(root), "Again");
    bench.tick();
    assert!(waited(&bench, device, &mut after).is_empty(), "within 60 s");

    bench.pass(Duration::from_secs(61));
    bench.hub.seen(device, bench.clock.monotonic());
    bench.post("surveyor", OWNER, PostKind::Question, None, "In view?");
    bench.tick();
    assert!(waited(&bench, device, &mut after).is_empty(), "in view");

    bench.pass(IN_VIEW);
    bench.switches(|switches| switches.needs_you = false);
    bench.post("surveyor", OWNER, PostKind::Question, None, "Off?");
    bench.tick();
    assert!(
        waited(&bench, device, &mut after).is_empty(),
        "switched off"
    );

    bench.switches(|switches| switches.replies = true);
    bench.pass(Duration::from_secs(61));
    bench.owner_writes(root);
    bench.store.unsubscribe_topic(root, OWNER).unwrap();
    bench.post("surveyor", "all", PostKind::Post, Some(root), "Unheard");
    bench.tick();
    assert!(
        waited(&bench, device, &mut after).is_empty(),
        "unsubscribed"
    );

    assert_eq!(rotate(&bench.config, &bench.store, "owner"), Ok(0));
    bench.hub.seen(device, bench.clock.monotonic());
    bench.hub.ask_test();
    bench.tick();
    assert_eq!(
        waited(&bench, device, &mut after),
        [("yard".into(), TEST_TITLE.into(), None)]
    );
}

/// With an Apple device and an open app registered each is delivered to. A
/// push key that cannot be read holds back only the Apple device, which is
/// sent once the key is back.
#[test]
fn an_unreadable_key_holds_back_no_open_app_and_loses_no_apple_send() {
    let (mut bench, _, _) = app_bench("open-app-key", 0o600);
    let apple = bench.keyed_app(TOKEN, "production", None);
    let device = open_app(&bench);
    let mut after = 0;
    let path = key_path(&bench.config);
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"not a key").unwrap();
    let root = bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert!(bench.pusher.tick(&bench.store).is_err());
    assert_eq!(
        waited(&bench, device, &mut after),
        [("surveyor".into(), "One?".into(), Some(root))]
    );
    std::fs::write(&path, good).unwrap();
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(payload(&got[0])["device"], json!(apple.to_string()));
    assert!(waited(&bench, device, &mut after).is_empty());
}

/// Progress that cannot be saved leaves no row behind, so the next tick
/// makes the notification once.
#[test]
fn a_failed_progress_save_does_not_repeat_a_waiting_row() {
    let mut bench = bench("open-app-save");
    let device = open_app(&bench);
    let mut after = 0;
    let root = bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    let other = rusqlite::Connection::open(&bench.config.database).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER refuse_save BEFORE INSERT ON push_delivery
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    assert!(bench.pusher.tick(&bench.store).is_err());
    other.execute_batch("DROP TRIGGER refuse_save").unwrap();
    bench.tick();
    assert_eq!(
        waited(&bench, device, &mut after),
        [("surveyor".into(), "One?".into(), Some(root))]
    );
}
