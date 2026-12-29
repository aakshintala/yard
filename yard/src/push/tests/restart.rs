//! Restart recovery prevents owner questions from being silently lost.
use super::*;

fn restart(bench: &mut Bench) {
    // A new process has a fresh monotonic epoch, but the same wall time.
    bench.clock = Arc::new(FakeClock::new(bench.clock.now()));
    bench.pusher = Pusher::new(
        bench.config.clone(),
        bench.clock.clone(),
        bench.hub.clone(),
        bench.fake.clone(),
        &bench.store,
    )
    .unwrap();
}

#[test]
fn recovery_drops_old_and_read_posts() {
    let mut bench = bench("recover-posts");
    let phone = bench.device(1);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "Retry?");
    assert_eq!(bench.tick().len(), 1);
    let read_retry = bench.post("surveyor", OWNER, PostKind::Question, None, "Read retry?");
    bench.fake.answer(500, None);
    assert_eq!(bench.tick().len(), 1);
    bench.store.mark_read(read_retry, read_retry).unwrap();
    bench.post("surveyor", OWNER, PostKind::Question, None, "Old?");
    // Only the unseen old post ages out. No sender tick handles it before
    // recovery, so the persisted cursor must actually pick it up.
    bench.pass(Duration::from_secs(3600));
    let read = bench.post("surveyor", OWNER, PostKind::Question, None, "Read?");
    bench.store.mark_read(read, read).unwrap();
    let unseen = bench.post("surveyor", OWNER, PostKind::Question, None, "Unseen?");
    restart(&mut bench);
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(phone.open(&got[0])["thread"], unseen);
    bench.pass(Duration::from_secs(30));
    assert!(
        bench.tick().is_empty(),
        "old and read retries were dropped at recovery"
    );
    restart(&mut bench);
    assert!(
        bench.tick().is_empty(),
        "completed obligations stay completed"
    );
}

#[test]
fn recovery_sends_owed_and_unseen_but_not_a_read_retry() {
    let mut bench = bench("recover-owed-unseen");
    let phone = bench.device(1);
    let owed = bench.post("surveyor", OWNER, PostKind::Question, None, "Owed?");
    let read = bench.post("surveyor", OWNER, PostKind::Question, None, "Already read?");
    bench.fake.answer(500, None);
    bench.fake.answer(500, None);
    assert_eq!(bench.tick().len(), 2);
    bench.store.mark_read(read, read).unwrap();
    let unseen = bench.post("surveyor", OWNER, PostKind::Question, None, "Not seen?");
    bench.pass(Duration::from_secs(30));
    restart(&mut bench);
    let got = bench.tick();
    assert_eq!(got.len(), 2);
    let mut threads: Vec<_> = got
        .iter()
        .map(|request| phone.open(request)["thread"].as_i64().unwrap())
        .collect();
    threads.sort_unstable();
    assert_eq!(threads, [owed, unseen]);
    restart(&mut bench);
    assert!(bench.tick().is_empty());
}

#[test]
fn restart_keeps_retry_deadlines_counts_and_drops_removed_devices() {
    let mut bench = bench("recover-schedule");
    let phone = bench.device(1);
    let laptop = bench.device(2);
    bench.fake.answer(429, Some(75));
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 2);
    bench
        .store
        .remove_push_device(laptop.id, OWNER, "removed")
        .unwrap();
    bench.pass(Duration::from_secs(30));
    restart(&mut bench);
    assert!(
        bench.tick().is_empty(),
        "removed device and future retry send nothing"
    );
    bench.pass(Duration::from_secs(44));
    assert!(bench.tick().is_empty());
    bench.pass(Duration::from_secs(1));
    bench.fake.answer(500, None);
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].endpoint, phone.endpoint);
    assert!(got[0].headers.get("Topic").is_some());
    restart(&mut bench);
    // The second failure waits 90 seconds, not the first failure's 30.
    bench.pass(Duration::from_secs(89));
    assert!(bench.tick().is_empty());
    bench.pass(Duration::from_secs(1));
    bench.fake.answer(500, None);
    assert_eq!(bench.tick().len(), 1);
    restart(&mut bench);
    bench.pass(Duration::from_secs(180));
    bench.fake.answer(500, None);
    assert_eq!(bench.tick().len(), 1);
    restart(&mut bench);
    bench.pass(Duration::from_secs(180));
    assert!(
        bench.tick().is_empty(),
        "three retries remain the limit across restarts"
    );
}

#[test]
fn a_read_thread_keeps_a_pending_confirmation_and_its_retry() {
    let mut bench = bench("read-confirmation");
    let phone = bench.device(1);
    let thread = bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        "Approve spending?",
    );
    assert_eq!(bench.tick().len(), 1);
    bench.pass(Duration::from_secs(60));
    // Reading at the exact creation time must not acknowledge the answer.
    bench.store.mark_read(thread, thread).unwrap();
    bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: None,
                topic: Some(thread),
                text: "Spend up to the plan.",
                recorded_by: "surveyor",
                said_at: bench.clock.now(),
            },
            &crate::store::Terms {
                keep_list: Some(crate::store::KeepItem::Spend),
                for_roles: vec!["coordinator".into()],
                ..crate::store::Terms::default()
            },
        )
        .unwrap();
    bench.fake.answer(500, None);
    let got = bench.tick();
    assert_eq!(
        got.len(),
        1,
        "a same-millisecond read does not suppress the first send"
    );
    assert_eq!(
        phone.open(&got[0])["title"],
        "Needs you to confirm an answer"
    );
    bench.pass(Duration::from_secs(1));
    bench.store.mark_read(thread, thread).unwrap();
    assert_eq!(bench.store.pending_answers().unwrap().len(), 1);
    bench.pass(Duration::from_secs(29));
    restart(&mut bench);
    let got = bench.tick();
    assert_eq!(
        got.len(),
        1,
        "opening the thread without confirming does not cancel the retry"
    );
    assert_eq!(
        phone.open(&got[0])["title"],
        "Needs you to confirm an answer"
    );
    assert_eq!(bench.store.pending_answers().unwrap().len(), 1);
}

#[test]
fn first_start_skips_existing_posts_and_preserves_nonempty_bad_keys() {
    let mut bench = bench("recover-first");
    bench.device(1);
    // Remove only the sender's migration-era initialization to model the
    // first start on an upgraded store that already has board history.
    let connection = rusqlite::Connection::open(&bench.config.database).unwrap();
    connection.execute("DELETE FROM push_delivery", []).unwrap();
    bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        "Before upgrade?",
    );
    restart(&mut bench);
    assert!(bench.tick().is_empty());
    let path = key_path(&bench.config);
    std::fs::write(&path, b"not a valid key").unwrap();
    assert!(PushKey::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"not a valid key");
}
