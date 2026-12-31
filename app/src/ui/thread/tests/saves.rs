//! Settings that cannot be saved, and a reply sent before a restart.

use super::*;

#[test]
fn a_failed_settings_write_shows_one_line_and_a_send_still_goes_out() {
    let dir = std::env::temp_dir().join(format!("t605-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    // A settings file under a regular file: every write to it fails, the value stays in memory.
    let mut prefs = rune::prefs::Prefs::at(blocker.join("prefs.json"));
    assert!(prefs.set("origin", KEPT).is_err());
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    rt.update(|st, _| {
        set_draft(st, "Yes");
        send(st, 10);
    });
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && !t.sending)
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "the send goes out");
    assert!(
        texts(&rt).contains(
            &"Could not save to this device: drafts are not kept if the app quits.".to_owned()
        ),
        "the failed write is shown"
    );
}

#[test]
fn with_settings_that_cannot_be_saved_a_send_still_reads_back_and_the_line_goes_after_a_saved_write()
 {
    let dir = std::env::temp_dir().join(format!("t605-read-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    let mut prefs = rune::prefs::Prefs::at(blocker.join("prefs.json"));
    assert!(prefs.set("origin", KEPT).is_err());
    let line = "Could not save to this device: drafts are not kept if the app quits.".to_owned();
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    // A reply the console stored without answering is read back from memory, not sent again.
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics/10/reply",
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    rt.update(|st, _| {
        set_draft(st, "Yes");
        send(st, 10);
    });
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none())
    });
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
    // One that never arrived says so.
    fake.lose_writes(false);
    rt.update(|st, _| {
        set_draft(st, "Again");
        send(st, 10);
    });
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing)
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert!(texts(&rt).contains(&line), "the failed write is shown");
    // The settings can be saved again: the next write clears the line.
    std::fs::remove_file(&blocker).unwrap();
    rt.update(|st, _| set_draft(st, "Saved"));
    rt.frame(1.0 / 60.0);
    assert!(!texts(&rt).contains(&line), "a saved write clears the line");
    let _ = std::fs::remove_dir_all(&dir);
}

const SAVE_LINE: &str = "Could not save to this device: drafts are not kept if the app quits.";

/// Settings that save now: thread 10 open over them. `break_saves` makes every later write fail
/// and `mend_saves` makes them work again, so a test can fail one write on its own.
fn savable(tag: &str) -> (Arc<Fake>, Runtime<State>, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("t605-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join("p").join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    (fake, rt, file)
}

/// A folder where the settings file was: every write of the settings fails, while the folder
/// beside it, where attached files are copied, still works.
fn break_saves(file: &std::path::Path) {
    let _ = std::fs::remove_file(file);
    std::fs::create_dir(file).unwrap();
}

fn mend_saves(file: &std::path::Path) {
    std::fs::remove_dir(file).unwrap();
}

fn unsaved(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| st.unsaved)
}

/// Sets the draft with no write to the settings, so the write under test is the first.
fn draft_unkept(st: &mut State, words: &str) {
    if let Screen::Thread(t) = st.top_mut() {
        t.draft = TextEdit::new(words);
    }
}

#[test]
fn a_failed_write_of_the_pending_send_alone_shows_the_line_and_a_saved_write_clears_it() {
    let (fake, mut rt, file) = savable("pending");
    assert!(!unsaved(&mut rt));
    break_saves(&file);
    let mut at_send = false;
    rt.update(|st, _| {
        draft_unkept(st, "Yes");
        send(st, 10);
        at_send = st.unsaved;
    });
    assert!(at_send, "the record of the send could not be saved");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && !t.sending)
    });
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "the send went out");
    assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
    mend_saves(&file);
    rt.update(|st, _| set_draft(st, "Saved"));
    rt.frame(1.0 / 60.0);
    assert!(!unsaved(&mut rt));
    assert!(
        !texts(&rt).contains(&SAVE_LINE.to_owned()),
        "a saved write clears the line"
    );
    let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
}

#[test]
fn a_failed_write_of_an_unsure_option_answer_alone_shows_the_line_and_a_saved_write_clears_it() {
    let (_fake, mut rt, file) = savable("answers");
    break_saves(&file);
    let sent = cards::Submitted {
        draft: "Note".into(),
        note: "Note".into(),
        files: Vec::new(),
        at: 0,
        close: false,
    };
    rt.update(|st, _| cards::unsure(st, 10, 18, sent));
    assert!(
        unsaved(&mut rt),
        "the answer that got no reply could not be saved"
    );
    mend_saves(&file);
    rt.update(|st, _| keep_unsure_answers(st, 10));
    assert!(!unsaved(&mut rt), "a saved write clears the line");
    let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
}

#[test]
fn a_failed_removal_of_a_kept_draft_alone_shows_the_line_and_a_saved_write_clears_it() {
    let (_fake, mut rt, file) = savable("removal");
    rt.update(|st, _| set_draft(st, "Kept"));
    assert!(!unsaved(&mut rt), "the draft was saved");
    break_saves(&file);
    rt.update(|st, _| set_draft(st, ""));
    assert!(unsaved(&mut rt), "the kept draft could not be removed");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
    mend_saves(&file);
    rt.update(|st, _| set_draft(st, "Again"));
    assert!(!unsaved(&mut rt), "a saved write clears the line");
    let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
}

#[test]
fn a_failed_write_of_the_files_attached_to_a_reply_alone_shows_the_line_and_a_saved_write_clears_it()
 {
    let (_fake, mut rt, file) = savable("files");
    break_saves(&file);
    paste_image(&mut rt);
    assert!(has(&rt, "chip-0"), "the file is attached for this run");
    assert!(unsaved(&mut rt), "the list of files could not be saved");
    assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
    mend_saves(&file);
    paste_image(&mut rt);
    assert!(!unsaved(&mut rt), "a saved write clears the line");
    assert!(!texts(&rt).contains(&SAVE_LINE.to_owned()));
    let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
}

/// Sends "Yes" from thread 10 with the settings in `file`, then drops the app before the
/// answer lands and opens thread 10 in a new one loaded from the same settings.
fn send_and_relaunch(fake: &Arc<Fake>, file: &std::path::Path) -> Runtime<State> {
    let mut prefs = rune::prefs::Prefs::at(file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    rt.update(|st, _| {
        set_draft(st, "Yes");
        send(st, 10);
    });
    drop(rt);
    // The request the old app made reaches the console, or is lost, after it is gone.
    let sent = fake.wait_for_writes(1, std::time::Duration::from_secs(30));
    assert!(sent, "the reply never reached the fake console");
    let mut rt = runtime(fake, rune::prefs::Prefs::at(file), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    // The reopened thread's read runs on a worker: held back, it cannot land (and settle the
    // send) before the hold is looked at.
    fake.hold_reads("/api/topics/10");
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    rt.frame(1.0 / 60.0);
    assert!(
        read(&mut rt, |st| shown(st).unwrap().checking()),
        "Send is held after the restart"
    );
    assert!(send_disabled(&mut rt));
    fake.release_reads();
    rt
}

fn write_to(fake: &Fake) {
    use crate::client::Fetch;
    let _ = fake.send_with(Method::Json, "http://h/api/topics/10/reply", b"{}", &[]);
}

/// t-604: with no write sent, the wait fails: it does not pass on its own.
#[test]
fn wait_for_writes_fails_when_no_write_is_sent() {
    let fake = Fake::console();
    assert!(!fake.wait_for_writes(1, std::time::Duration::from_millis(20)));
    write_to(&fake);
    assert!(
        !fake.wait_for_writes(2, std::time::Duration::from_millis(20)),
        "one write is not two"
    );
}

/// t-604: a write held back keeps the wait blocked until it reaches the fake, and a lost
/// write counts, though the fake never records it.
#[test]
fn wait_for_writes_blocks_until_the_write_reaches_the_fake() {
    for stored in [true, false] {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(stored);
        let (go, held) = std::sync::mpsc::channel::<()>();
        let sender = {
            let fake = Arc::clone(&fake);
            std::thread::spawn(move || {
                held.recv().unwrap();
                write_to(&fake);
            })
        };
        // The write is held back: nothing has reached the fake, so the wait cannot be met.
        assert!(!fake.wait_for_writes(1, std::time::Duration::from_millis(20)));
        go.send(()).unwrap();
        assert!(
            fake.wait_for_writes(1, std::time::Duration::from_secs(30)),
            "stored: {stored}"
        );
        sender.join().unwrap();
        assert_eq!(
            fake.written().len(),
            usize::from(stored),
            "stored: {stored}"
        );
    }
}

#[test]
fn a_reply_sent_before_a_restart_is_held_and_read_back_both_ways() {
    let dir = std::env::temp_dir().join(format!("yard-thread-pending-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // yardd holds the post: the read-back finds it.
    let file = dir.join("held.json");
    let fake = Arc::new(Fake::console());
    fake.lose_writes(true);
    fake.serve(
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    let mut rt = send_and_relaunch(&fake, &file);
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert_eq!(draft_text(&mut rt), "");
    rt.update(|st, _| send(st, 10));
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
    drop(rt);
    // yardd does not hold it: Send is offered again with the draft.
    let file = dir.join("lost.json");
    let fake = Arc::new(Fake::console());
    fake.lose_writes(false);
    let mut rt = send_and_relaunch(&fake, &file);
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing)
        })
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(draft_text(&mut rt), "Yes");
    assert!(!send_disabled(&mut rt), "Send is offered again");
    std::fs::remove_dir_all(&dir).ok();
}

/// The reopened thread's read may land before the first frame is drawn. The read is not held
/// here: the test waits until the console has answered it (a condition, not a clock), then
/// draws the frame. The hold goes either way.
#[test]
fn a_read_that_lands_before_the_first_frame_of_a_reopened_thread_drops_the_hold() {
    let dir = std::env::temp_dir().join(format!("yard-thread-race-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("race.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let unsure = Unsure {
        draft: "Yes".into(),
        words: "Yes".into(),
        picks: Default::default(),
        files: Vec::new(),
        attached: 0,
        at: crate::ui_tests::NOW,
        send: 1,
        check: Check::Reading,
        read: None,
    };
    crate::prefs::set(&mut prefs, &unsure_key(KEPT, 10), &unsure).unwrap();
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics/10",
        with_owner_post("Yes", crate::ui_tests::NOW + 1000),
    );
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    let answered = |fake: &Fake| {
        fake.answered()
            .iter()
            .filter(|u| u.ends_with("/api/topics/10"))
            .count()
    };
    let before = answered(&fake);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    // The worker has been answered: it queues the result at once, ahead of the frame.
    while answered(&fake) == before {
        std::thread::yield_now();
    }
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert!(
        !send_disabled(&mut rt),
        "the read found the post: the hold is dropped"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_reply_with_files_sent_before_a_restart_is_found_by_its_file_count() {
    let dir =
        std::env::temp_dir().join(format!("yard-thread-pending-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("files.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    // What a send with one attached file saved when it started: no file ids yet.
    let unsure = Unsure {
        draft: "Yes".into(),
        words: "Yes".into(),
        picks: Default::default(),
        files: Vec::new(),
        attached: 1,
        at: crate::ui_tests::NOW,
        send: 1,
        check: Check::Reading,
        read: None,
    };
    crate::prefs::set(&mut prefs, &unsure_key(KEPT, 10), &unsure).unwrap();
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/10", with_owner_files("Yes", Some(101)));
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && t.unsure.is_none())
    });
    assert!(
        writes(&fake, 10, "reply").is_empty(),
        "nothing is sent again"
    );
    std::fs::remove_dir_all(&dir).ok();
}
