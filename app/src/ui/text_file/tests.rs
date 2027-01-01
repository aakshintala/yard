//! A text file on a screen of its own, opened from a post, the channel's shelf and a thread's
//! rail, at 390 and 1800.

use std::sync::Arc;

use rune::{Key, Runtime, SelectionCopyBudget, SelectionCopyStep};
use serde_json::{Value, json};

use super::*;
use crate::fixtures::Fake;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, element, has, home_settled, kept, on_screen, press, read, rect,
    runtime, tap, texts, until,
};

/// Long enough to be wider than either window.
const LONG: &str = "name,area,state,owner,opened,closed,note,the,row,goes,on,and,on,past,the,window,\
    edge,and,on,past,the,window,edge,and,on,past,the,window,edge,and,on,past,the,window,edge,end";

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// A file as the server gives it on a post or a shelf item.
fn file(id: u64, name: &str, kind: &str, size: u64) -> Value {
    json!({"id": id, "name": name, "kind": kind, "size": size, "width": null, "height": null,
        "removed": false, "missing": false})
}

fn serve_text(fake: &Fake, id: u64, said: &str) {
    let body = json!({"id": id, "name": "", "kind": "", "text": said});
    fake.serve(&format!("/api/files/{id}/text"), body.to_string());
}

/// A shelf item of thread 500 holding `file`.
fn item(at: usize, file: &Value) -> Value {
    json!({"id": 40 + at, "kind": "file", "ref": file["id"].to_string(), "title": file["name"],
        "by": "owner", "at": 0, "topic": 500, "file": file})
}

/// Thread 500, long enough to scroll, with `files` on its last post and on its shelf.
fn serve_thread(fake: &Fake, files: &[Value]) {
    let mut thread: Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap()).unwrap();
    thread["id"] = 500.into();
    let posts = thread["posts"].as_array_mut().unwrap();
    let mut long = posts
        .iter()
        .find(|p| p["question"].is_null())
        .unwrap()
        .clone();
    long["text"] = "Filler. ".repeat(60).into();
    for i in 0..20 {
        long["id"] = (1000 + i).into();
        posts.push(long.clone());
    }
    posts.last_mut().unwrap()["files"] = files.to_vec().into();
    thread["shelf"] = files
        .iter()
        .enumerate()
        .map(|(at, f)| item(at, f))
        .collect();
    fake.serve("/api/topics/500", thread.to_string());
}

/// The channel `identities`' shelf, holding `files`.
fn channel_shelf(fake: &Arc<Fake>, size: (f32, f32), files: &[Value]) -> Runtime<State> {
    let items: Vec<Value> = files
        .iter()
        .enumerate()
        .map(|(at, f)| item(at, f))
        .collect();
    let body = json!({"pinned": [], "tickets": [], "items": items});
    fake.serve("/api/works/identities/shelf", body.to_string());
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("channel-identities");
    until(&mut rt, |st| {
        st.open().any(|s| {
            matches!(s, Screen::Channel(c)
                if matches!(c.read, crate::ui::channel::Read::Ready) && c.nav.is_some())
        })
    });
    frames(&mut rt, 1);
    rt.click("channel-shelf");
    until(&mut rt, crate::ui::shelf::settled);
    frames(&mut rt, 1);
    rt
}

#[derive(Clone, Copy, Debug)]
enum From {
    Post,
    Shelf,
    Rail,
}

/// The screen a press on `file` is made on.
fn before(fake: &Arc<Fake>, size: (f32, f32), from: From, file: &Value) -> Runtime<State> {
    let files = std::slice::from_ref(file);
    let mut rt = match from {
        From::Shelf => return channel_shelf(fake, size, files),
        From::Post | From::Rail => {
            serve_thread(fake, files);
            opened(fake, size, 500)
        }
    };
    frames(&mut rt, 30);
    if let From::Rail = from {
        // Under 900 the rail is a sheet behind the thread's ⋯.
        if size.0 >= crate::ui::WIDE {
            rt.click("thread-rail");
        } else {
            tap(&mut rt, "thread-more");
            frames(&mut rt, 30);
            tap(&mut rt, "thread-details");
        }
        frames(&mut rt, 30);
    }
    rt
}

/// Presses `file` where `from` shows it.
fn press_file(rt: &mut Runtime<State>, from: From, file: &Value) {
    match from {
        From::Post => tap(rt, &format!("file-{}", file["id"])),
        From::Shelf => rt.click("shelf-row-40"),
        From::Rail => {
            let name = file["name"].as_str().unwrap();
            let row = on_screen(rt)
                .into_iter()
                .find(|e| {
                    e.key.as_deref().is_some_and(|k| k.starts_with("rail-row-"))
                        && e.label.as_deref() == Some(name)
                })
                .and_then(|e| e.key)
                .expect(name);
            rt.click(&row);
        }
    }
    frames(rt, 1);
}

fn landed(st: &State) -> bool {
    matches!(st.top(), Screen::TextFile(f) if !matches!(f.read, Read::Loading))
}

/// The file screen over `from`, with `file`'s read landed.
fn open_file(fake: &Arc<Fake>, size: (f32, f32), from: From, file: &Value) -> Runtime<State> {
    let mut rt = before(fake, size, from, file);
    press_file(&mut rt, from, file);
    until(&mut rt, landed);
    frames(&mut rt, 2);
    rt
}

/// Whether the screen `from` presses on is back on top.
fn is_back(rt: &mut Runtime<State>, from: From) -> bool {
    read(rt, |st| match from {
        From::Shelf => matches!(st.top(), Screen::Shelf(_)),
        From::Post | From::Rail => matches!(st.top(), Screen::Thread(t) if t.id == 500),
    })
}

const KINDS: [(&str, &str, &str); 4] = [
    ("notes.md", "markdown", "# Notes\n\nThe plan."),
    ("queue.txt", "text", "one line\nand another"),
    ("rows.csv", "csv", "a,b\n1,2"),
    ("data.json", "json", "{\n  \"ticks\": \"```\"\n}"),
];

#[test]
fn each_kind_opens_from_a_post_the_shelf_and_the_rail_and_back_returns() {
    for size in [PHONE, WIDE] {
        for from in [From::Post, From::Shelf, From::Rail] {
            for (at, (name, kind, said)) in KINDS.into_iter().enumerate() {
                let case = format!("{kind} from {from:?} at {}", size.0);
                let fake = Arc::new(Fake::console());
                let id = 70 + at as u64;
                serve_text(&fake, id, said);
                let mut rt = open_file(&fake, size, from, &file(id, name, kind, 300));
                let shown = texts(&rt);
                assert!(rt.take_url_requests().is_empty(), "{case}");
                assert!(shown.iter().any(|t| t == name), "{case}: {shown:?}");
                assert!(has(&rt, "file-browser"), "{case}");
                match kind {
                    "markdown" => {
                        assert!(shown.iter().any(|t| t == "Notes"), "{case}: {shown:?}");
                        assert!(shown.iter().any(|t| t == "The plan."), "{case}: {shown:?}");
                    }
                    "json" => {
                        let all = shown.join("\n");
                        assert!(all.contains("ticks"), "{case}: {shown:?}");
                        assert!(!all.contains("````"), "the fence is not drawn: {shown:?}");
                    }
                    _ => assert!(shown.iter().any(|t| t == said), "{case}: {shown:?}"),
                }
                tap(&mut rt, "back");
                frames(&mut rt, 2);
                assert!(is_back(&mut rt, from), "{case}");
                assert!(!has(&rt, "text-file"), "{case}");
            }
        }
    }
}

#[test]
fn closing_returns_to_the_thread_where_it_was_scrolled() {
    for from in [From::Post, From::Rail] {
        let fake = Arc::new(Fake::console());
        serve_text(&fake, 70, "said");
        let notes = file(70, "notes.txt", "text", 4);
        let mut rt = before(&fake, WIDE, from, &notes);
        let offset = |rt: &Runtime<State>| rt.scroll_offset_f64("thread-posts").expect("scrolls").1;
        frames(&mut rt, 60);
        let at = offset(&rt);
        press_file(&mut rt, from, &notes);
        until(&mut rt, landed);
        frames(&mut rt, 60);
        press(&mut rt, Key::Escape);
        frames(&mut rt, 60);
        assert!(is_back(&mut rt, from), "{from:?}");
        let now = offset(&rt);
        assert!((now - at).abs() < 1.0, "{from:?}: {now}, not {at}");
    }
}

#[test]
fn a_file_over_a_megabyte_and_the_other_kinds_open_in_the_browser() {
    let over = files::TEXT_MOST + 1;
    let mut cases: Vec<(&str, &str, u64)> = KINDS.iter().map(|(n, k, _)| (*n, *k, over)).collect();
    cases.extend([
        ("page.html", "html", 300),
        ("mark.svg", "svg", 300),
        ("paper.pdf", "pdf", 300),
    ]);
    for from in [From::Post, From::Shelf, From::Rail] {
        for (name, kind, size) in &cases {
            let fake = Arc::new(Fake::console());
            let entry = file(70, name, kind, *size);
            let mut rt = before(&fake, WIDE, from, &entry);
            press_file(&mut rt, from, &entry);
            assert_eq!(
                rt.take_url_requests(),
                [files::viewer(KEPT, 70)],
                "{name} of {size} from {from:?}"
            );
            assert!(!has(&rt, "text-file"), "{name} from {from:?}");
        }
        // At the limit it still opens in the app.
        let fake = Arc::new(Fake::console());
        serve_text(&fake, 70, "said");
        let entry = file(70, "big.txt", "text", files::TEXT_MOST);
        let mut rt = open_file(&fake, WIDE, from, &entry);
        assert!(has(&rt, "file-text"), "{from:?}");
        assert!(rt.take_url_requests().is_empty(), "{from:?}");
    }
}

#[test]
fn it_says_loading_then_that_a_read_failed_and_retry_reads_again() {
    for from in [From::Post, From::Shelf, From::Rail] {
        let fake = Arc::new(Fake::console());
        let notes = file(70, "notes.txt", "text", 4);
        let mut rt = before(&fake, PHONE, from, &notes);
        // Nothing serves the text yet, so the read is refused.
        fake.hold_reads("/api/files/70/text");
        press_file(&mut rt, from, &notes);
        assert!(
            texts(&rt).contains(&"Loading".to_owned()),
            "{:?}",
            texts(&rt)
        );
        assert!(
            element(&rt, "file-save").is_some_and(|e| e.disabled),
            "the action is disabled while loading"
        );
        tap(&mut rt, "file-save");
        assert!(
            rt.core_mut().take_share(Arc::new(|| {})).is_none(),
            "loading cannot open a share sheet"
        );
        fake.release_reads();
        until(&mut rt, landed);
        frames(&mut rt, 1);
        assert!(
            texts(&rt).contains(&"Could not read it".to_owned()),
            "{:?}",
            texts(&rt)
        );
        assert!(has(&rt, "file-browser"), "the browser is still offered");
        assert!(!has(&rt, "file-save"), "failed reads have no action");
        serve_text(&fake, 70, "read at last");
        rt.click("file-retry");
        until(&mut rt, landed);
        frames(&mut rt, 1);
        assert!(
            texts(&rt).contains(&"read at last".to_owned()),
            "{:?}",
            texts(&rt)
        );
        assert!(!has(&rt, "file-retry"));
    }
}

#[test]
fn markdown_holding_raw_html_is_drawn_as_text() {
    let fake = Arc::new(Fake::console());
    let said = "Before <b>bold</b> after.\n\n<script>alert(1)</script>\n\n<div>boxed</div>";
    serve_text(&fake, 70, said);
    let rt = open_file(&fake, WIDE, From::Post, &file(70, "raw.md", "markdown", 80));
    let all = texts(&rt).join("\n");
    for tag in [
        "<b>bold</b>",
        "<script>alert(1)</script>",
        "<div>boxed</div>",
    ] {
        assert!(all.contains(tag), "{tag}: {all}");
    }
}

#[test]
fn a_link_in_markdown_opens_and_a_ticket_opens_over_the_file() {
    let fake = Arc::new(Fake::console());
    serve_text(
        &fake,
        70,
        "[the notes](https://example.com/notes)\n\nSee t-44.",
    );
    let mut rt = open_file(
        &fake,
        WIDE,
        From::Post,
        &file(70, "links.md", "markdown", 80),
    );
    let link = |rt: &Runtime<State>, words: &str| {
        let found = on_screen(rt)
            .into_iter()
            .find(|e| e.role == "link" && e.text.as_deref() == Some(words));
        let [x, y, w, h] = found.unwrap_or_else(|| panic!("no link {words}")).rect;
        [x + w / 2.0, y + h / 2.0]
    };
    let [x, y] = link(&rt, "the notes");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(&mut rt, 2);
    assert_eq!(rt.take_url_requests(), ["https://example.com/notes"]);
    let [x, y] = link(&rt, "t-44");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    until(&mut rt, |st| matches!(st.top(), Screen::Ticket(_)));
    frames(&mut rt, 2);
    rt.update(|st, _| crate::ui::back(st));
    frames(&mut rt, 60);
    assert!(has(&rt, "text-file"), "back is the file");
}

#[test]
fn csv_and_plain_text_are_not_wrapped_and_scroll_sideways() {
    for (name, kind) in [("rows.csv", "csv"), ("log.txt", "text")] {
        let fake = Arc::new(Fake::console());
        serve_text(&fake, 70, &format!("{LONG}\nshort"));
        let mut rt = open_file(&fake, PHONE, From::Post, &file(70, name, kind, 400));
        let [x, y, w, h] = rect(&rt, "file-text");
        assert!(w > PHONE.0 * 2.0, "{name}: {w}");
        assert!(h < 60.0, "{name}: two lines, not wrapped: {h}");
        rt.wheel_xy(x + 20.0, y + h / 2.0, -200.0, 0.0);
        frames(&mut rt, 30);
        let across = rt.scroll_offset_f64("file-body").expect("it scrolls").0;
        assert!(across.abs() > 100.0, "{name}: {across}");
    }
}

#[test]
fn the_text_can_be_selected() {
    for (kind, said) in [
        ("text", "plenty of words to select"),
        ("markdown", "plenty of words to select"),
        // Drawn as a code block, which is its own text in Rune's Markdown.
        ("json", "[\"plenty of words to select\"]"),
    ] {
        let fake = Arc::new(Fake::console());
        serve_text(&fake, 70, said);
        let mut rt = open_file(&fake, WIDE, From::Post, &file(70, "words", kind, 30));
        let found = on_screen(&rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some(said))
            .expect("the words");
        let [x, y, _, h] = found.rect;
        let y = y + h / 2.0;
        rt.pointer_move(x + 1.0, y);
        rt.pointer_down(x + 1.0, y);
        for i in 1..=8 {
            rt.pointer_move(x + 1.0 + 12.0 * i as f32, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x + 97.0, y);
        frames(&mut rt, 2);
        let mut selected = None;
        rt.update(|_, tx| selected = tx.text_selection().map(|s| s.text.clone()));
        let selected = selected.unwrap_or_else(|| panic!("{kind}: nothing selected"));
        assert!(
            !selected.is_empty() && said.starts_with(&selected),
            "{kind}: {selected:?}"
        );
        // What Copy puts on the clipboard.
        let mut job = rt.begin_selection_copy().expect(kind);
        let SelectionCopyStep::Complete(copied) =
            rt.step_selection_copy(&mut job, SelectionCopyBudget::default())
        else {
            panic!("{kind}: not copied in one step");
        };
        assert_eq!(copied.text(), selected, "{kind}");
    }
}

#[test]
fn a_loaded_markdown_file_offers_to_save_a_copy() {
    let fake = Arc::new(Fake::console());
    serve_text(&fake, 70, "See t-44.");
    let rt = open_file(
        &fake,
        WIDE,
        From::Post,
        &file(70, "notes.md", "markdown", 10),
    );
    assert!(
        texts(&rt).iter().any(|text| text == "Save a copy…"),
        "no save action: {:?}",
        texts(&rt)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn desktop_saves_original_text_and_handles_cancel_and_errors() {
    for (id, name, kind, said) in [
        (70, "notes.md", "markdown", "See t-44.\r\n"),
        (71, "data.json", "json", "{\"ticks\":\"```\"}"),
    ] {
        let fake = Arc::new(Fake::console());
        serve_text(&fake, id, said);
        let mut rt = open_file(&fake, WIDE, From::Post, &file(id, name, kind, 30));
        tap(&mut rt, "file-save");
        assert_eq!(rt.file_dialog().unwrap().1.file_name.as_deref(), Some(name));
        let dir = std::env::temp_dir().join(format!("yard-text-save-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        rt.resolve_file_dialog(Some(path.clone())).unwrap();
        frames(&mut rt, 1);
        assert_eq!(std::fs::read(&path).unwrap(), said.as_bytes());
        std::fs::remove_dir_all(&dir).unwrap();

        tap(&mut rt, "file-save");
        rt.resolve_file_dialog(None).unwrap();
        frames(&mut rt, 1);
        assert!(read(&mut rt, |st| st.notice.is_none()));
        tap(&mut rt, "file-save");
        rt.resolve_file_dialog(Some(path)).unwrap();
        frames(&mut rt, 1);
        assert_eq!(
            read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())),
            Some(format!("Couldn't save {name}"))
        );
        tap(&mut rt, "file-save");
        rt.core_mut().refuse_file_dialog("no portal");
        frames(&mut rt, 1);
        assert_eq!(
            read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
            Some("Couldn't open the file picker.")
        );
    }
}

#[test]
fn phone_shares_original_text_under_its_name() {
    let fake = Arc::new(Fake::console());
    let said = "See t-44.\r\n";
    serve_text(&fake, 70, said);
    let mut rt = open_file(
        &fake,
        PHONE,
        From::Post,
        &file(70, "notes.md", "markdown", 20),
    );
    tap(&mut rt, "file-save");
    let shown = rt
        .core_mut()
        .take_share(Arc::new(|| {}))
        .expect("share sheet");
    let [path] = shown.share.files.as_slice() else {
        panic!("one file")
    };
    assert_eq!(path.file_name().unwrap(), "notes.md");
    assert_eq!(std::fs::read(path).unwrap(), said.as_bytes());
    let path = path.clone();
    shown.reply.send(Ok(None));
    frames(&mut rt, 1);
    assert!(!path.exists());
}

#[test]
fn open_in_browser_opens_the_viewer() {
    let fake = Arc::new(Fake::console());
    serve_text(&fake, 70, "said");
    let mut rt = open_file(&fake, PHONE, From::Shelf, &file(70, "a.txt", "text", 4));
    rt.click("file-browser");
    assert_eq!(rt.take_url_requests(), [files::viewer(KEPT, 70)]);
}

#[test]
fn a_markdown_file_is_drawn_at_390_and_1800() {
    let said = "# Rollout\n\nThe plan is in [the notes](https://example.com/notes).\n\n\
        | Step | Owner |\n| --- | --- |\n| Ship | the chief |\n\n\
        - one\n- two\n\n```sh\nyardd --help\n```";
    for (size, name) in [(PHONE, "text-file-390"), (WIDE_WINDOW, "text-file-1800")] {
        let fake = Arc::new(Fake::console());
        serve_text(&fake, 70, said);
        let plan = file(70, "rollout.md", "markdown", 120);
        let mut rt = open_file(&fake, size, From::Shelf, &plan);
        // The column box, its 16 points of padding included, is at most 960 wide and centred;
        // on a phone it is the window's width.
        let [x, _, w, _] = rect(&rt, "file-text");
        let (want_x, want_w) = if size == PHONE {
            (0.0, PHONE.0)
        } else {
            (420.0, 960.0)
        };
        assert!((x - want_x).abs() < 0.5, "{name}: x {x}, not {want_x}");
        assert!((w - want_w).abs() < 0.5, "{name}: w {w}, not {want_w}");
        compare(&mut rt, name);
    }
}

/// A wide window: the column is centred at its 960-point width.
const WIDE_WINDOW: (f32, f32) = (1800.0, 1100.0);

#[test]
fn a_long_markdown_file_scrolls_from_the_margins_of_a_wide_window() {
    let fake = Arc::new(Fake::console());
    serve_text(&fake, 70, &"A paragraph of the plan.\n\n".repeat(80));
    let long = file(70, "long.md", "markdown", 2000);
    let mut rt = open_file(&fake, WIDE_WINDOW, From::Shelf, &long);
    // The scroll area is the window's width, so its scroll bar sits at the window's edge.
    let [x, _, w, _] = rect(&rt, "file-body");
    assert!(x.abs() < 0.5, "file-body starts at the window's edge: {x}");
    assert!(
        (w - WIDE_WINDOW.0).abs() < 0.5,
        "file-body is the window's width: {w}"
    );
    // A wheel over the left margin, outside the column, scrolls the file.
    rt.wheel_xy(100.0, 400.0, 0.0, -200.0);
    frames(&mut rt, 30);
    let down = rt.scroll_offset_f64("file-body").expect("it scrolls").1;
    assert!(
        down > 100.0,
        "a wheel over the margin scrolls the file: {down}"
    );
}
