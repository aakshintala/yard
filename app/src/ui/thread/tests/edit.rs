//! Editing a post (`super::edit`, `super::history`): Edit on the owner's own post, the draft it
//! sets aside, Save with the revision it read, the server's refusals, and the edited mark with
//! its history, on the iPhone and in the Mac's window.

use rune::TouchPhase;
use serde_json::{Value, json};

use super::*;
use crate::ui::channel::Place;
use crate::ui::thread::edit as rules;

const AT: i64 = 1_796_209_800_000;
const MINUTE: i64 = 60_000;
const SIZES: [(f32, f32); 2] = [PHONE, MAC];
const EDIT: &str = "/api/posts/12/edit";
const HISTORY: &str = "/api/posts/12/history";

/// Taps the thread box's + and says whether it offered files: the iPhone's menu, or the picker
/// in a window, where other panes hold boxes with a + of their own.
fn plus_offers_files(rt: &mut Runtime<State>, size: (f32, f32)) -> bool {
    if size == PHONE {
        crate::ui_tests::tap(rt, "attach-plus");
        frames(rt);
        return has(rt, "attach-file");
    }
    let [left, ..] = rect(rt, "reply");
    let [x, y, w, h] = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("attach") && e.rect[0] >= left - 16.0)
        .expect("the thread box's +")
        .rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(rt);
    rt.file_dialog().is_some()
}

/// Drops a file on the thread's box.
fn drop_file(rt: &mut Runtime<State>) {
    let path = std::env::temp_dir().join(format!("yard-edit-drop-{}.txt", std::process::id()));
    std::fs::write(&path, "dropped").unwrap();
    let [x, y, w, h] = rect(rt, "reply");
    rt.drop_files(vec![path], Some((x + w / 2.0, y + h / 2.0)));
    // A drop lands on the frame after the one that aims it.
    frames(rt);
}

fn post(id: u64, sender: &str, text: &str) -> Value {
    json!({"id": id, "at": AT + (id as i64 - 10) * MINUTE, "sender": sender, "kind": "reply",
        "text": text, "revision": 1})
}

fn thread(posts: &[Value]) -> String {
    json!({"id": 10, "title": "Touch ID", "state": "open", "members": ["design", "owner"],
        "posts": posts})
    .to_string()
}

/// The owner's root, a role's answer, and the owner's post 12 at revision 2, saying `words`.
fn posts(words: &str, revision: u64) -> Vec<Value> {
    let mut last = post(12, "owner", words);
    last["revision"] = revision.into();
    last["edited"] = (revision > 1).into();
    vec![
        post(10, "owner", "The first wording"),
        post(11, "design", "A role's answer"),
        last,
    ]
}

fn fake() -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/10", thread(&posts("The second wording", 2)));
    fake
}

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

/// Opens the controls of the post keyed `key`: a long press on the iPhone, a right click in a
/// window.
fn menu(rt: &mut Runtime<State>, size: (f32, f32), key: &str) {
    // What shows of it: a list's top row may be partly under the header.
    let [x, y, w, h] = crate::ui_tests::element(rt, key).unwrap().visible;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    menu_at(rt, size, x, y);
}

fn menu_at(rt: &mut Runtime<State>, size: (f32, f32), x: f32, y: f32) {
    if size == PHONE {
        rt.touch(1, TouchPhase::Started, x, y, 0.0);
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    } else {
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
    }
    frames(rt);
}

fn choose_edit(rt: &mut Runtime<State>, size: (f32, f32), key: &str) {
    menu(rt, size, key);
    crate::ui_tests::tap(rt, "menu-edit");
    frames(rt);
}

fn retype(rt: &mut Runtime<State>, words: &'static str) {
    rt.update(move |st, _| set_draft(st, words));
    frames(rt);
}

fn can_save(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| shown(st).is_some_and(rules::ready))
}

fn editing(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| shown(st).is_some_and(Thread::editing))
}

fn saves(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(EDIT))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn says(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn ended(st: &State) -> bool {
    shown(st).is_some_and(|t| !t.editing() && t.idle())
}

fn problem_shown(rt: &mut Runtime<State>) {
    for _ in 0..600 {
        if has(rt, "edit-problem") {
            return;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no problem shown: {:?}", texts(rt));
}

#[test]
fn save_writes_the_new_text_at_the_revision_read_and_puts_the_draft_back() {
    for size in SIZES {
        let fake = fake();
        fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":3,"edited":true}"#);
        let mut rt = opened(&fake, size, 10);
        retype(&mut rt, "Half a reply");
        // Added without the box taking the keys, as nothing here is about the keyboard.
        rt.update(|st, tx| {
            let file = ("draft.png".to_string(), png(4, 4));
            crate::ui::attach::add(st, crate::ui::attach::Target::Reply(10), vec![file], tx);
        });
        frames(&mut rt);
        assert!(has(&rt, "chip-0"), "{size:?}");
        choose_edit(&mut rt, size, "acts-12");
        assert!(
            has(&rt, "editing") && has(&rt, "editing-cancel"),
            "{size:?}"
        );
        assert!(says(&rt, "Editing your post"), "{size:?}");
        assert_eq!(draft_text(&mut rt), "The second wording", "{size:?}");
        assert!(!can_save(&mut rt), "the text is unchanged");
        assert!(
            !has(&rt, "chip-0"),
            "the draft's file is set aside: {size:?}"
        );
        assert!(
            !plus_offers_files(&mut rt, size),
            "an edit changes text only: {size:?}"
        );
        paste_image(&mut rt);
        drop_file(&mut rt);
        assert!(
            !has(&rt, "chip-0"),
            "nothing is pasted or dropped in: {size:?}"
        );
        retype(&mut rt, "  ");
        assert!(
            !can_save(&mut rt),
            "a post without files is not saved blank"
        );
        retype(&mut rt, "A third wording");
        assert!(can_save(&mut rt));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, ended);
        assert_eq!(
            saves(&fake),
            [json!({"at": 2, "text": "A third wording"})],
            "{size:?}"
        );
        assert!(writes(&fake, 10, "reply").is_empty(), "an edit is no reply");
        assert_eq!(draft_text(&mut rt), "Half a reply", "{size:?}");
        frames(&mut rt);
        assert!(!has(&rt, "editing"), "{size:?}");
        assert!(
            has(&rt, "chip-0") && !has(&rt, "chip-1"),
            "the draft's file is back: {size:?}"
        );
        drop_file(&mut rt);
        assert!(has(&rt, "chip-1"), "a drop attaches again: {size:?}");
        assert!(plus_offers_files(&mut rt, size), "{size:?}");
    }
}

#[test]
fn cancel_and_escape_put_the_draft_back_and_write_nothing() {
    for size in SIZES {
        let fake = fake();
        let mut rt = opened(&fake, size, 10);
        retype(&mut rt, "Half a reply");
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Changed my mind");
        crate::ui_tests::tap(&mut rt, "editing-cancel");
        frames(&mut rt);
        assert!(!editing(&mut rt), "{size:?}");
        assert_eq!(draft_text(&mut rt), "Half a reply", "{size:?}");
        if size == MAC {
            choose_edit(&mut rt, size, "acts-12");
            assert_eq!(
                draft_text(&mut rt),
                "The second wording",
                "the edit was forgotten"
            );
            press(&mut rt, Key::Escape);
            frames(&mut rt);
            assert!(!editing(&mut rt), "Escape cancels");
            assert_eq!(draft_text(&mut rt), "Half a reply");
            assert!(has(&rt, "thread-bar"), "the thread stays");
            press(&mut rt, Key::Escape);
            frames(&mut rt);
            assert!(!has(&rt, "thread-bar"), "the next Escape closes the thread");
        }
        assert!(saves(&fake).is_empty());
    }
}

#[test]
fn an_unfinished_edit_holds_the_box_against_another_edit_and_a_quote() {
    for size in SIZES {
        let fake = fake();
        let mut rt = opened(&fake, size, 10);
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Half changed");
        choose_edit(&mut rt, size, "acts-10");
        assert!(
            says(&rt, "Finish or cancel your edit first"),
            "{size:?}: {:?}",
            texts(&rt)
        );
        assert_eq!(draft_text(&mut rt), "Half changed", "{size:?}");
        rt.update(quote_last);
        frames(&mut rt);
        assert!(!has(&rt, "quoting"), "{size:?}");
        rt.update(|st, tx| send_answer(st, 10, tx));
        frames(&mut rt);
        assert!(writes(&fake, 10, "reply").is_empty(), "{size:?}");
    }
}

#[test]
fn an_unfinished_edit_and_the_draft_it_set_aside_are_kept_across_a_relaunch() {
    for size in SIZES {
        let fake = fake();
        fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":3,"edited":true}"#);
        let name = format!("yard-thread-edit-{}-{}", std::process::id(), size.0);
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let open_on = |prefs| {
            let mut rt = runtime(&fake, prefs, size);
            rt.update(|st, _| home::refresh(st));
            until(&mut rt, home_settled);
            rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
            until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
            frames(&mut rt);
            rt
        };
        let mut rt = open_on(prefs);
        retype(&mut rt, "Half a reply");
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Half changed");
        // Leaving the thread keeps it, and so does quitting.
        rt.update(|st, _| crate::ui::back(st));
        drop(rt);
        let mut rt = open_on(rune::prefs::Prefs::at(&file));
        assert!(editing(&mut rt), "{size:?}");
        assert_eq!(draft_text(&mut rt), "Half changed", "{size:?}");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, ended);
        assert_eq!(
            saves(&fake),
            [json!({"at": 2, "text": "Half changed"})],
            "{size:?}"
        );
        assert_eq!(draft_text(&mut rt), "Half a reply", "{size:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

fn quoting(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| shown(st).and_then(|t| t.quoting))
}

/// A runtime on the settings in `file`, with thread 10 open and read.
fn relaunched(fake: &Arc<Fake>, file: &std::path::Path, size: (f32, f32)) -> Runtime<State> {
    let mut prefs = rune::prefs::Prefs::at(file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(fake, prefs, size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    reopen(&mut rt);
    rt
}

fn reopen(rt: &mut Runtime<State>) {
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(rt, |st| shown(st).is_some_and(|t| t.idle()));
    frames(rt);
}

#[test]
fn the_quote_of_the_draft_set_aside_is_kept_across_leaving_and_a_relaunch() {
    for size in SIZES {
        for cancel in [true, false] {
            let fake = fake();
            let name = format!("yard-edit-quote-{}-{}-{cancel}", std::process::id(), size.0);
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("prefs.json");
            let mut rt = relaunched(&fake, &file, size);
            retype(&mut rt, "Half a reply");
            rt.update(|st, _| answer(st, 10, 11));
            choose_edit(&mut rt, size, "acts-12");
            retype(&mut rt, "Half changed");
            // Left and opened again, then quit and started again.
            rt.update(|st, _| crate::ui::back(st));
            frames(&mut rt);
            reopen(&mut rt);
            assert!(editing(&mut rt), "{size:?}");
            drop(rt);
            let mut rt = relaunched(&fake, &file, size);
            assert!(editing(&mut rt), "{size:?}");
            if cancel {
                crate::ui_tests::tap(&mut rt, "editing-cancel");
            } else {
                fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":3,"edited":true}"#);
                crate::ui_tests::tap(&mut rt, "send");
            }
            until(&mut rt, ended);
            frames(&mut rt);
            assert_eq!(draft_text(&mut rt), "Half a reply", "{size:?}");
            assert!(
                has(&rt, "quoting"),
                "{size:?}: the box shows what it answers"
            );
            fake.answer_writes(200, r#"{"ok":true}"#);
            crate::ui_tests::tap(&mut rt, "send");
            until(&mut rt, |st| {
                shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty())
            });
            assert_eq!(writes(&fake, 10, "reply")[0]["reply_to"], 11, "{size:?}");
            // The quote went with the reply: the next visit answers no post.
            drop(rt);
            let mut rt = relaunched(&fake, &file, size);
            assert_eq!(quoting(&mut rt), None, "{size:?}");
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

#[test]
fn an_edit_that_ends_with_its_thread_closed_leaves_the_drafts_quote_for_the_next_visit() {
    let fake = fake();
    fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":3,"edited":true}"#);
    let mut rt = opened(&fake, PHONE, 10);
    retype(&mut rt, "Half a reply");
    rt.update(|st, _| answer(st, 10, 11));
    choose_edit(&mut rt, PHONE, "acts-12");
    retype(&mut rt, "Mine");
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "send");
    rt.update(|st, _| crate::ui::back(st));
    frames(&mut rt);
    fake.release_writes();
    until(&mut rt, |st| st.saving.is_empty());
    assert_eq!(saves(&fake).len(), 1);
    reopen(&mut rt);
    assert!(!editing(&mut rt));
    assert_eq!(draft_text(&mut rt), "Half a reply");
    assert_eq!(quoting(&mut rt), Some(11));
    // Held by that screen now, as any draft's quote is: a later visit starts without it.
    rt.update(|st, _| crate::ui::back(st));
    frames(&mut rt);
    reopen(&mut rt);
    assert_eq!(quoting(&mut rt), None);
}

#[test]
fn a_reply_taken_while_an_edit_is_open_takes_its_quote_with_it() {
    let fake = fake();
    fake.answer_writes(200, r#"{"ok":true}"#);
    let mut rt = opened(&fake, PHONE, 10);
    retype(&mut rt, "A whole reply");
    rt.update(|st, _| answer(st, 10, 11));
    frames(&mut rt);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "send");
    choose_edit(&mut rt, PHONE, "acts-12");
    assert!(editing(&mut rt) && read(&mut rt, |st| shown(st).unwrap().sending));
    fake.release_writes();
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| !t.sending && t.idle())
    });
    assert_eq!(writes(&fake, 10, "reply")[0]["reply_to"], 11);
    rt.update(|st, _| crate::ui::back(st));
    frames(&mut rt);
    reopen(&mut rt);
    assert!(editing(&mut rt));
    crate::ui_tests::tap(&mut rt, "editing-cancel");
    frames(&mut rt);
    assert_eq!(draft_text(&mut rt), "");
    assert_eq!(quoting(&mut rt), None);
}

#[test]
fn a_post_changed_since_it_was_opened_shows_the_current_text_and_waits_for_a_second_save() {
    for size in SIZES {
        let fake = fake();
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"revision","post":12,"revision":5,"text":"Changed elsewhere"}"#,
        );
        let mut rt = opened(&fake, size, 10);
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Mine");
        crate::ui_tests::tap(&mut rt, "send");
        problem_shown(&mut rt);
        assert!(
            says(&rt, "This post changed since you opened it"),
            "{size:?}"
        );
        assert!(
            has(&rt, "edit-current") && says(&rt, "Changed elsewhere"),
            "{size:?}"
        );
        assert_eq!(draft_text(&mut rt), "Mine", "{size:?}");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(saves(&fake).len(), 1, "never sent again without a press");
        crate::ui_tests::compare(&mut rt, &format!("thread-editing-{}", size.0));
        fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":6,"edited":true}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, ended);
        assert_eq!(
            saves(&fake)[1],
            json!({"at": 5, "text": "Mine"}),
            "{size:?}"
        );
    }
}

#[test]
fn a_refused_edit_keeps_the_typed_text_and_says_why() {
    let refusals = [
        (
            403,
            "protected",
            "this post is protected and cannot be edited",
        ),
        (403, "author", "only the author edits a post"),
        (413, "size", "the post is too long"),
    ];
    for size in SIZES {
        for (status, error, why) in refusals {
            let fake = fake();
            let body = json!({"ok": false, "error": error, "detail": why}).to_string();
            fake.answer_writes(status, &body);
            let mut rt = opened(&fake, size, 10);
            choose_edit(&mut rt, size, "acts-12");
            retype(&mut rt, "Mine");
            crate::ui_tests::tap(&mut rt, "send");
            problem_shown(&mut rt);
            assert!(
                says(&rt, &format!("Not saved: {why}")),
                "{size:?}: {:?}",
                texts(&rt)
            );
            assert!(editing(&mut rt) && can_save(&mut rt), "{size:?}");
            assert_eq!(draft_text(&mut rt), "Mine", "{size:?}");
        }
    }
}

#[test]
fn a_save_with_no_reply_is_read_back_before_it_is_offered_again() {
    for size in SIZES {
        // The server took it: the read shows the typed text, so the edit is done.
        let fake = fake();
        fake.lose_writes(true);
        fake.after_write(
            &format!("POST {EDIT}"),
            "/api/topics/10",
            thread(&posts("Mine", 3)),
        );
        let mut rt = opened(&fake, size, 10);
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Mine");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, ended);
        assert_eq!(saves(&fake).len(), 1, "{size:?}");
        assert_eq!(draft_text(&mut rt), "", "{size:?}");

        // It never arrived: the read shows the old text, so Save is offered again.
        let fake = self::fake();
        fake.lose_writes(false);
        let mut rt = opened(&fake, size, 10);
        choose_edit(&mut rt, size, "acts-12");
        retype(&mut rt, "Mine");
        crate::ui_tests::tap(&mut rt, "send");
        problem_shown(&mut rt);
        assert!(
            says(&rt, "Not saved: Yard did not answer"),
            "{size:?}: {:?}",
            texts(&rt)
        );
        assert!(can_save(&mut rt), "{size:?}");
        assert_eq!(draft_text(&mut rt), "Mine", "{size:?}");
        fake.answer_writes(200, r#"{"ok":true,"post":12,"revision":3,"edited":true}"#);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(saves(&fake).is_empty(), "never sent again without a press");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, ended);
        assert_eq!(saves(&fake), [json!({"at": 2, "text": "Mine"})], "{size:?}");
    }
}

#[test]
fn a_save_whose_read_back_fails_is_not_offered_until_a_read_lands() {
    let fake = fake();
    fake.lose_writes(false);
    let mut rt = opened(&fake, PHONE, 10);
    choose_edit(&mut rt, PHONE, "acts-12");
    retype(&mut rt, "Mine");
    fake.fail_reads("/api/topics/10", Some(500));
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    frames(&mut rt);
    assert!(has(&rt, "edit-waiting"), "{:?}", texts(&rt));
    assert!(!can_save(&mut rt));
    fake.fail_reads("/api/topics/10", None);
    rt.frame(5.5);
    problem_shown(&mut rt);
    assert!(can_save(&mut rt));
}

#[test]
fn edit_is_offered_on_the_owners_unprotected_posts_only() {
    for size in SIZES {
        for (id, offered) in [(10, false), (11, false), (12, true)] {
            let fake = fake();
            let mut all = posts("The second wording", 2);
            all[0]["text"] = "RATIFIED the plan".into();
            fake.serve("/api/topics/10", thread(&all));
            let mut rt = opened(&fake, size, 10);
            menu(&mut rt, size, &format!("acts-{id}"));
            assert!(has(&rt, "menu-copy"), "{size:?}: no menu on {id}");
            assert_eq!(has(&rt, "menu-edit"), offered, "{size:?}: post {id}");
        }
    }
}

#[test]
fn a_decision_an_answer_a_card_and_an_event_are_not_editable() {
    let editable = |change: fn(&mut Value)| {
        let mut p = post(12, "owner", "Words");
        change(&mut p);
        rules::editable(&serde_json::from_value(p).unwrap())
    };
    assert!(editable(|_| {}));
    assert!(editable(|p| p["kind"] = "question".into()));
    assert!(!editable(|p| p["sender"] = "design".into()));
    assert!(!editable(|p| p["kind"] = "decision".into()));
    assert!(!editable(|p| p["kind"] = "answer".into()));
    assert!(!editable(|p| p["kind"] = "event".into()));
    assert!(!editable(|p| p["card"] = json!({"v": 1})));
    assert!(!editable(
        |p| p["card_answer"] = json!({"source": "send", "values": {}})
    ));
    assert!(!editable(|p| p["text"] = "RATIFIED yes".into()));
}

fn versions() -> String {
    json!([
        {"revision": 1, "text": "The frist wording", "by": "owner", "at": AT + 5 * MINUTE},
        {"revision": 2, "text": "The second wordng", "by": "owner", "at": AT + 10 * MINUTE},
    ])
    .to_string()
}

#[test]
fn the_edited_mark_opens_the_history_newest_first_and_a_failed_read_can_be_retried() {
    for size in SIZES {
        let fake = fake();
        fake.serve("/api/topics/10", thread(&posts("The second wording", 3)));
        fake.serve(HISTORY, versions());
        fake.fail_reads(HISTORY, Some(500));
        let mut rt = opened(&fake, size, 10);
        assert!(has(&rt, "edited-12") && !has(&rt, "edited-10"), "{size:?}");
        if size == PHONE {
            let [_, _, w, h] = rect(&rt, "edited-12");
            assert!(w >= 44.0 && h >= 44.0, "a {w} by {h} press area");
        }
        crate::ui_tests::tap(&mut rt, "edited-12");
        until(&mut rt, |st| st.history.is_some());
        for _ in 0..600 {
            if has(&rt, "history-retry") {
                break;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        fake.fail_reads(HISTORY, None);
        crate::ui_tests::tap(&mut rt, "history-retry");
        for _ in 0..600 {
            if has(&rt, "version-0") {
                break;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        frames(&mut rt);
        // Newest first: the text now, then each earlier one. The list's copy of the text now is
        // the last on the screen, over the thread's own.
        let shown = texts(&rt);
        let at = |w: &str| {
            shown
                .iter()
                .rposition(|t| t == w)
                .unwrap_or_else(|| panic!("{size:?}: no {w:?} in {shown:?}"))
        };
        assert!(
            at("The second wording") < at("The second wordng"),
            "{size:?}: {shown:?}"
        );
        assert!(
            at("The second wordng") < at("The frist wording"),
            "{size:?}: {shown:?}"
        );
        crate::ui_tests::compare(&mut rt, &format!("thread-history-{}", size.0));
    }
}

#[test]
fn edit_on_a_channel_entry_opens_its_thread_with_the_box_in_the_edit() {
    // A window tall enough to show the entry whole: a channel that scrolls opens at its foot,
    // and the top of its first entry would be under the header.
    for size in [PHONE, (MAC.0, 1400.0)] {
        let fake = Arc::new(Fake::console());
        let query = "work=identities&state=any&order=started";
        let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
            crate::fixtures::topics::THREADS,
            query,
        ))
        .unwrap();
        for t in page["topics"].as_array_mut().unwrap() {
            if t["id"] == 75 {
                t["from"] = "owner".into();
                t["root_text"] = "The root as typed".into();
                t["root_edited"] = true.into();
            }
        }
        fake.serve(&format!("/api/topics?{query}"), page.to_string());
        let root = json!({"id": 75, "at": AT, "sender": "owner", "kind": "note",
            "text": "The root as typed", "revision": 2, "edited": true});
        fake.serve(
            "/api/topics/75",
            json!({"id": 75, "title": "Long", "state": "open", "members": ["owner"],
                "posts": [root]})
            .to_string(),
        );
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| {
            let place = Place::Channel(
                crate::client::topics::Channel::Work("identities".into()),
                "identities".into(),
            );
            crate::ui::channel::open(st, place)
        });
        for _ in 0..600 {
            if has(&rt, "edited-75") {
                break;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        frames(&mut rt);
        assert!(
            has(&rt, "edited-75"),
            "{size:?}: the entry says it was edited"
        );
        let head = crate::ui_tests::element(&rt, "acts-entry-80")
            .unwrap()
            .visible;
        let head_point = (head[0] + head[2] - 40.0, head[1] + 18.0);
        for key in ["new-replies", "mark-all-read"] {
            if let Some(e) = crate::ui_tests::element(&rt, key) {
                let [x, y, w, h] = e.visible;
                assert!(
                    !(head_point.0 >= x
                        && head_point.0 < x + w
                        && head_point.1 >= y
                        && head_point.1 < y + h),
                    "{size:?} {key}: {:?}",
                    e.visible
                );
            }
        }
        menu_at(&mut rt, size, head_point.0, head_point.1);
        assert!(has(&rt, "menu-copy"), "{size:?}: {:?}", texts(&rt));
        crate::ui_tests::press(&mut rt, rune::Key::Escape);
        frames(&mut rt);
        let [x, y, w, h] = crate::ui_tests::element(&rt, "acts-entry-75")
            .unwrap()
            .visible;
        let bubble = crate::ui_tests::element(&rt, "replies-75").unwrap().visible;
        let point = (x + w - 40.0, bubble[1] + bubble[3] / 2.0);
        let inside = |r: [f32; 4], (px, py): (f32, f32)| {
            px >= r[0] && px < r[0] + r[2] && py >= r[1] && py < r[1] + r[3]
        };
        assert!(inside([x, y, w, h], point));
        for key in ["new-replies", "mark-all-read", "replies-75", "edited-75"] {
            if let Some(e) = crate::ui_tests::element(&rt, key) {
                assert!(
                    !inside(e.visible, point),
                    "{size:?} {key} {:?} {point:?}",
                    e.visible
                );
            }
        }
        menu_at(&mut rt, size, point.0, point.1);
        assert!(has(&rt, "menu-edit"), "{size:?}: {:?}", texts(&rt));
        crate::ui_tests::tap(&mut rt, "menu-edit");
        frames(&mut rt);
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.id == 75 && t.editing())
        });
        assert_eq!(draft_text(&mut rt), "The root as typed", "{size:?}");
    }
}

#[test]
fn edit_on_a_direct_message_opens_its_thread_with_the_box_in_the_edit() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut standing: Value = serde_json::from_str(include_str!(
            "../../../../../yard/console/fixtures/threads/90.json"
        ))
        .unwrap();
        let message = &mut standing["posts"][1];
        message["sender"] = "owner".into();
        message["text"] = "The message as typed".into();
        message["revision"] = 2.into();
        message["edited"] = true.into();
        fake.serve("/api/topics/90", standing.to_string());
        let root = json!({"id": 91, "at": AT, "sender": "owner", "kind": "note",
            "text": "The message as typed", "revision": 2, "edited": true});
        fake.serve(
            "/api/topics/91",
            json!({"id": 91, "title": "Short", "state": "open", "members": ["owner"],
                "posts": [root]})
            .to_string(),
        );
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        crate::ui_tests::tap(&mut rt, "role-coordinator");
        for _ in 0..600 {
            if has(&rt, "edited-91") {
                break;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        frames(&mut rt);
        assert!(
            has(&rt, "edited-91"),
            "{size:?}: the message says it was edited"
        );
        menu(&mut rt, size, "acts-91");
        assert!(has(&rt, "menu-edit"), "{size:?}: {:?}", texts(&rt));
        crate::ui_tests::tap(&mut rt, "menu-edit");
        frames(&mut rt);
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.id == 91 && t.editing())
        });
        assert_eq!(draft_text(&mut rt), "The message as typed", "{size:?}");
    }
}

/// An edit changes no skills, so a picked one would be shown and never followed.
#[test]
fn a_slash_is_text_while_a_post_is_edited() {
    for size in SIZES {
        let fake = fake();
        let mut rt = opened(&fake, size, 10);
        until(&mut rt, |_| !crate::ui::skills::loading());
        choose_edit(&mut rt, size, "acts-12");
        assert!(editing(&mut rt), "{size:?}");
        for c in " /diagnose ".chars() {
            crate::ui_tests::press(&mut rt, rune::Key::Text(c.to_string()));
            frames(&mut rt);
            assert!(!has(&rt, "reply-panel"), "{size:?}");
        }
        let (text, pills) = read(&mut rt, |st| {
            let t = shown(st).unwrap();
            (t.draft.text.clone(), t.draft.pills().count())
        });
        assert_eq!((text.as_str(), pills), ("The second wording /diagnose ", 0));
    }
}
