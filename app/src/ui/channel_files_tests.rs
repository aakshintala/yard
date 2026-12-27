//! A thread's entry draws its root's files. On a Direct page it draws them as the open thread
//! draws them on the root (t-775): an image within the entry's width that holds its space and
//! opens at full size on a press, and a row for any other kind. In a channel's list an image is a
//! small square instead (t-1753).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::super::image::thumb::SIDE;
use super::tests::{EVAL, opened};
use super::{Read, Screen, State, home};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, element, has, home_settled, kept, rect, runtime, texts, until,
};

/// Home at `size`, then the coordinator's page with its threads read.
pub(crate) fn coordinator(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "role-coordinator");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if !matches!(c.read, Read::Loading)))
    });
    rt
}

#[test]
fn an_entry_whose_root_has_an_image_draws_it_and_a_press_opens_it() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        serve_root_files(&fake, |_| {});
        fake.file(
            5,
            &crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png),
        );
        let mut rt = coordinator(&fake, size);
        // Thread 90's root holds image 5, 600 by 800.
        assert!(has(&rt, "file-5"), "{size:?}: the root's image is drawn");
        let [x, y, w, h] = rect(&rt, "file-5");
        let entry = rect(&rt, "entry-90");
        assert!(
            x >= entry[0] && x + w <= entry[0] + entry[2] + 0.5,
            "{size:?}: within the entry"
        );
        assert!(
            y >= entry[1] && y + h <= entry[1] + entry[3] + 0.5,
            "{size:?}: its space is held"
        );
        assert!(h <= super::super::image::TALL + 0.5, "{size:?}: {w}x{h}");
        assert!(
            (w / h - 0.75).abs() < 0.01,
            "{size:?}: held from its size: {w}x{h}"
        );
        // Its pixels are read from the channel's origin and decoded, not only its space held.
        until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
        crate::ui_tests::tap(&mut rt, "file-5");
        until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
        until(&mut rt, |_| super::super::image::full_loaded(KEPT, 5));
    }
}

/// The coordinator's Direct threads, with thread 90's root files changed by `f`. Thread 90 is the
/// fixture's standing topic, drawn as messages; it is served here as a split thread, an entry
/// with its root's files, which these tests are about.
pub(crate) fn serve_root_files(fake: &Fake, f: impl FnOnce(&mut Value)) {
    let mut page: Value = serde_json::from_str(include_str!(
        "../../../yard/console/fixtures/direct/coordinator.json"
    ))
    .unwrap();
    page["standing"] = Value::Null;
    f(&mut page["topics"][0]["root_files"]);
    fake.serve("/api/direct/coordinator", page.to_string());
}

#[test]
fn an_entry_whose_root_has_no_files_draws_as_before() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        serve_root_files(&fake, |files| *files = json!([]));
        let rt = coordinator(&fake, size);
        assert!(has(&rt, "entry-90"), "{size:?}");
        assert!(!has(&rt, "file-5"), "{size:?}: no file is drawn");
    }
}

/// A file of another kind on a root is a row, as on a post.
#[test]
fn an_entry_draws_a_root_document_as_a_row() {
    let fake = Arc::new(Fake::console());
    serve_root_files(&fake, |files| {
        files[0]["kind"] = "pdf".into();
        files[0]["name"] = "touch-id-prompt.pdf".into();
        files[0]["width"] = Value::Null;
        files[0]["height"] = Value::Null;
    });
    let mut rt = coordinator(&fake, PHONE);
    assert!(has(&rt, "file-5"));
    assert!(texts(&rt).contains(&"touch-id-prompt.pdf".to_owned()));
    crate::ui_tests::tap(&mut rt, "file-5");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), [format!("{KEPT}/files/5")]);
}

/// Picture `id`, 600 by 800, as a post's `files[]` names it.
fn picture_file(id: u64, name: &str) -> Value {
    json!({"id": id, "name": name, "kind": "png", "size": 3059, "width": 600, "height": 800,
        "removed": false, "missing": false})
}

fn png() -> Vec<u8> {
    crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png)
}

/// The eval channel's `threads` threads, the oldest first, where thread 500's root holds `files`,
/// as its own thread does. Thread 500 is the one numbered `threads - above`, and the others' ids
/// count from it, as the list is in id order.
fn serve_channel(fake: &Fake, threads: u64, above: u64, files: &Value) {
    let template =
        serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()["topics"][0]
            .clone();
    let rows: Vec<Value> = (1..=threads)
        .map(|i| {
            let mut row = template.clone();
            let holds = i == threads - above;
            row["id"] = (500 + i - (threads - above)).into();
            row["title"] = format!("Thread {i}").into();
            row["root_text"] = format!("Thread {i}").into();
            row["root_more"] = false.into();
            row["at"] = (1_796_000_000_000 + i * 60_000).into();
            row["replies"] = 1.into();
            row["owes"] = json!([]);
            row["root_files"] = if holds { files.clone() } else { json!([]) };
            row
        })
        .collect();
    let body = json!({ "topics": rows }).to_string();
    fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
    let mut thread: Value = serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
    thread["id"] = 500.into();
    thread["posts"][0]["files"] = files.clone();
    fake.serve("/api/topics/500", thread.to_string());
}

/// Scrolls the channel's list up a step and lets it settle.
fn scroll_up(rt: &mut Runtime<State>, size: (f32, f32)) {
    rt.wheel(size.0 - 100.0, 400.0, 100.0);
    frames(rt);
}

/// Frames enough for a move to end. Not `settle_all`, which pins the channel's list to its foot
/// again, and so would lose where it was scrolled to.
fn frames(rt: &mut Runtime<State>) {
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

/// A press on the middle of what shows of `key`, with no `settle_all` before it.
fn press(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = element(rt, key).expect("on the screen").visible;
    assert!(w > 0.0 && h > 0.0, "{key} is clipped away");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
}

/// The channel at `size`, holding one thread whose root has `files`.
fn in_channel(fake: &Arc<Fake>, size: (f32, f32), files: Value) -> Runtime<State> {
    serve_channel(fake, 1, 0, &files);
    opened(fake, size, "channel-eval")
}

fn label(rt: &Runtime<State>, key: &str) -> String {
    element(rt, key)
        .and_then(|e| e.label)
        .unwrap_or_else(|| panic!("{key} has no label"))
}

fn tooltip(rt: &mut Runtime<State>, key: &str) -> Option<String> {
    let [x, y, w, h] = rect(rt, key);
    // Off it first: a press takes a tooltip away until the pointer comes back.
    rt.pointer_move(0.0, 0.0);
    rt.frame(1.0);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    rt.help_tooltip().map(|(text, _)| text.to_owned())
}

fn thread_open(st: &State) -> bool {
    matches!(st.top(), Screen::Thread(t) if matches!(t.read, crate::ui::thread::Read::Ready(_)))
}

#[test]
fn a_channel_entry_draws_a_small_square_and_the_open_thread_the_picture() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.file(5, &png());
        let mut rt = in_channel(&fake, size, json!([picture_file(5, "a.png")]));
        until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
        rt.frame(1.0 / 60.0);
        let [_, _, w, h] = rect(&rt, "file-5");
        assert_eq!([w, h], [SIDE, SIDE], "{size:?}");
        assert_eq!(label(&rt, "file-5"), "Image, a.png");
        // The space beside the thumbnail is inert; the bubble opens the thread.
        let [_, y, _, h] = rect(&rt, "file-5");
        let [ex, _, ew, _] = rect(&rt, "entry-500");
        let (px, py) = (ex + ew - 20.0, y + h / 2.0);
        rt.pointer_move(px, py);
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(1.0 / 60.0);
        assert!(!crate::ui_tests::read(&mut rt, thread_open));
        crate::ui_tests::tap(&mut rt, "replies-500");
        until(&mut rt, thread_open);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        // At the Mac's width the channel's list stays beside the thread: the thread's picture is
        // the wider of the two keyed so.
        let [_, _, w, h] = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("file-5"))
            .map(|e| e.rect)
            .max_by(|a, b| a[2].total_cmp(&b[2]))
            .expect("the thread draws the picture");
        assert!(
            w > SIDE && h > SIDE,
            "{size:?}: the open thread keeps its size: {w}x{h}"
        );
        assert!((w / h - 0.75).abs() < 0.01, "{size:?}: {w}x{h}");
    }
}

#[test]
fn several_pictures_wrap_in_rows_in_the_post_order() {
    let fake = Arc::new(Fake::console());
    let files: Vec<Value> = (1..=7)
        .map(|i| picture_file(i, &format!("{i}.png")))
        .collect();
    for i in 1..=7 {
        fake.file(i, &png());
    }
    let rt = in_channel(&fake, PHONE, Value::Array(files));
    let at: Vec<[f32; 4]> = (1..=7).map(|i| rect(&rt, &format!("file-{i}"))).collect();
    assert!(at.iter().all(|r| r[2] == SIDE && r[3] == SIDE), "{at:?}");
    let mut wrapped = 0;
    for pair in at.windows(2) {
        let ([x, y, ..], [next_x, next_y, ..]) = (pair[0], pair[1]);
        if next_y == y {
            assert!((next_x - x - SIDE - 8.0).abs() < 0.5, "{at:?}");
        } else {
            wrapped += 1;
            assert!((next_y - y - SIDE - 8.0).abs() < 0.5, "{at:?}");
            assert!((next_x - at[0][0]).abs() < 0.5, "{at:?}");
        }
    }
    assert!(
        wrapped > 0,
        "seven squares do not fit the phone's width: {at:?}"
    );
}

#[test]
fn a_press_on_a_thumbnail_opens_the_picture_and_back_keeps_the_scroll() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.file(5, &png());
        serve_channel(&fake, 30, 10, &json!([picture_file(5, "a.png")]));
        let mut rt = opened(&fake, size, "channel-eval");
        // Scrolls up from the foot until the thumbnail shows.
        let shows = |rt: &Runtime<State>| {
            element(rt, "file-5").is_some_and(|e| e.visible[3] == SIDE && e.rect[1] > 150.0)
        };
        assert!(!shows(&rt), "{size:?}: it starts off the screen");
        let mut steps = 0;
        while !shows(&rt) {
            scroll_up(&mut rt, size);
            steps += 1;
            assert!(steps < 60, "{size:?}: the thumbnail never showed");
        }
        let before = rect(&rt, "file-5");
        press(&mut rt, "file-5");
        until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
        until(&mut rt, |_| super::super::image::full_loaded(KEPT, 5));
        frames(&mut rt);
        press(&mut rt, "back");
        frames(&mut rt);
        assert_eq!(rect(&rt, "file-5"), before, "{size:?}");
    }
}

#[test]
fn a_thumbnail_is_read_only_as_it_nears_the_screen() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        fake.file(5, &png());
        // Far above the foot, where the channel opens.
        serve_channel(&fake, 30, 25, &json!([picture_file(5, "a.png")]));
        let mut rt = opened(&fake, size, "channel-eval");
        frames(&mut rt);
        let shows = |rt: &Runtime<State>| element(rt, "file-5").is_some_and(|e| e.visible[3] > 0.0);
        assert!(!shows(&rt), "{size:?}: it starts off the screen");
        assert!(
            !super::super::image::tile_asked(KEPT, 5),
            "{size:?}: read before it is near"
        );
        let mut steps = 0;
        while !shows(&rt) {
            scroll_up(&mut rt, size);
            steps += 1;
            assert!(steps < 60, "{size:?}: the thumbnail never showed");
        }
        until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
    }
}

/// The square is covered by the picture's middle, the rest cropped away: neither letterboxed nor
/// squashed.
#[test]
fn a_thumbnail_is_filled_by_the_picture_and_cropped_to_fit() {
    // Three times as wide as tall, in red, green and blue thirds.
    let banded = ::image::RgbImage::from_fn(300, 100, |x, _| {
        let mut band = [0; 3];
        band[(x / 100) as usize] = 255;
        ::image::Rgb(band)
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    banded
        .write_to(&mut bytes, ::image::ImageFormat::Png)
        .unwrap();
    let fake = Arc::new(Fake::console());
    fake.file(5, &bytes.into_inner());
    let mut file = picture_file(5, "a.png");
    file["width"] = 300.into();
    file["height"] = 100.into();
    let mut rt = in_channel(&fake, PHONE, json!([file]));
    until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let [x, y, w, h] = rect(&rt, "file-5");
    let screen = rect(&rt, "kit-root");
    let (wide, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = wide as f32 / screen[2];
    // The middle and each side, clear of the rounded corners.
    for [dx, dy] in [
        [0.5, 0.5],
        [0.04, 0.5],
        [0.96, 0.5],
        [0.5, 0.04],
        [0.5, 0.96],
    ] {
        let (px, py) = (((x + w * dx) * scale) as u32, ((y + h * dy) * scale) as u32);
        let i = ((py * wide + px) * 4) as usize;
        let [r, g, b] = [rgba[i], rgba[i + 1], rgba[i + 2]];
        assert!(g > 200 && r < 60 && b < 60, "at {dx},{dy}: {r},{g},{b}");
    }
}

#[test]
fn a_loading_thumbnail_holds_its_square_and_says_so() {
    let fake = Arc::new(Fake::console());
    fake.file(5, &png());
    fake.hold_reads("/api/files/5");
    let mut rt = in_channel(&fake, PHONE, json!([picture_file(5, "a.png")]));
    assert_eq!(label(&rt, "file-5"), "Image, a.png, loading");
    let (square, entry) = (rect(&rt, "file-5"), rect(&rt, "entry-500"));
    assert_eq!(square[2..], [SIDE, SIDE]);
    fake.release_reads();
    until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
    rt.frame(1.0 / 60.0);
    assert_eq!(label(&rt, "file-5"), "Image, a.png");
    assert_eq!(rect(&rt, "file-5"), square, "nothing moves as it loads");
    assert_eq!(rect(&rt, "entry-500"), entry);
}

#[test]
fn a_failed_thumbnail_is_a_retry_square_that_reads_again() {
    for size in [PHONE, WIDE] {
        // The fake holds no bytes for file 5: the read fails, as it does offline.
        let fake = Arc::new(Fake::console());
        let mut rt = in_channel(&fake, size, json!([picture_file(5, "a.png")]));
        until(&mut rt, |_| super::super::image::tile_failed(KEPT, 5));
        rt.frame(1.0 / 60.0);
        assert_eq!(rect(&rt, "file-5")[2..], [SIDE, SIDE]);
        assert_eq!(
            label(&rt, "file-5"),
            "Image, a.png, could not be loaded, Retry"
        );
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.contains("could not") || t == "Retry"),
            "no words"
        );
        if size == WIDE {
            assert_eq!(
                tooltip(&mut rt, "file-5").as_deref(),
                Some("a.png could not be loaded. Retry")
            );
        }
        fake.file(5, &png());
        crate::ui_tests::tap(&mut rt, "file-5");
        assert!(
            matches!(read_top(&mut rt), Top::Channel),
            "{size:?}: opens nothing"
        );
        until(&mut rt, |_| super::super::image::loaded(KEPT, 5));
        rt.frame(1.0 / 60.0);
        assert_eq!(label(&rt, "file-5"), "Image, a.png");
        if size == WIDE {
            assert_eq!(tooltip(&mut rt, "file-5").as_deref(), Some("a.png"));
        }
    }
}

enum Top {
    Channel,
    Other,
}

fn read_top(rt: &mut Runtime<State>) -> Top {
    crate::ui_tests::read(rt, |st| match st.top() {
        Screen::Channel(_) => Top::Channel,
        _ => Top::Other,
    })
}

#[test]
fn a_removed_and_a_missing_picture_keep_their_places_as_sentences() {
    // The longest name the console takes, 120 bytes, with nowhere to break.
    let long = &format!("{}.png", "a".repeat(116));
    let mut removed = picture_file(6, long);
    removed["removed"] = true.into();
    let mut missing = picture_file(7, "c.png");
    missing["missing"] = true.into();
    let fake = Arc::new(Fake::console());
    fake.file(5, &png());
    fake.file(8, &png());
    let files = json!([
        picture_file(5, "a.png"),
        removed,
        missing,
        picture_file(8, "d.png")
    ]);
    let mut rt = in_channel(&fake, PHONE, files);
    for scale in [1.0, 3.0] {
        rt.set_system_text_scale(scale);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(shown.contains(&format!("{long} was removed")), "{shown:?}");
        assert!(shown.contains(&"c.png is missing".to_owned()), "{shown:?}");
        let [ex, _, ew, _] = rect(&rt, "entry-500");
        let at: Vec<[f32; 4]> = (5..=8).map(|i| rect(&rt, &format!("file-{i}"))).collect();
        for r in &at {
            assert!(
                r[0] >= ex && r[0] + r[2] <= ex + ew + 0.5,
                "{scale}: {at:?}"
            );
        }
        // In the post's order: each is after the one before it, or on a lower line.
        for pair in at.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(
                b[1] >= a[1] + a[3] || b[0] >= a[0] + a[2],
                "{scale}: {at:?}"
            );
        }
        assert!(
            at[1][3] > at[2][3],
            "{scale}: the long sentence wraps: {at:?}"
        );
        let words = element(&rt, "file-6")
            .and_then(|e| e.text_size)
            .expect("a text");
        assert!(
            words[0] <= at[1][2] + 0.5,
            "{scale}: the name runs past the row: {words:?}"
        );
        assert_eq!([at[0][2], at[3][3]], [SIDE, SIDE]);
    }
}

#[test]
fn a_thumbnail_keeps_the_menu_with_remove_file() {
    let fake = Arc::new(Fake::console());
    fake.file(5, &png());
    let mut rt = in_channel(
        &fake,
        crate::ui_tests::MAC,
        json!([picture_file(5, "a.png")]),
    );
    let [x, y, w, h] = rect(&rt, "file-5");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "menu-remove-file"), "{:?}", texts(&rt));
    assert!(matches!(read_top(&mut rt), Top::Channel));
}

/// The kept drawings of a channel with one picture and with several (`screens/`), on the Mac and
/// iPhone, light and dark.
#[test]
fn the_channel_with_pictures_is_drawn() {
    let shapes = [
        (801, 1200, 800),
        (802, 600, 800),
        (803, 800, 400),
        (804, 500, 500),
        (805, 400, 900),
    ];
    for (count, shown) in [(1, "one"), (5, "several")] {
        for (size, on) in [(PHONE, "phone"), (crate::ui_tests::MAC, "mac")] {
            for (dark, shade) in [(false, "light"), (true, "dark")] {
                let fake = Arc::new(Fake::console());
                let mut files = Vec::new();
                for &(id, w, h) in &shapes[..count] {
                    let bytes =
                        crate::pictures::tests::picture(w, h, false, ::image::ImageFormat::Png);
                    fake.file(id, &bytes);
                    let mut file = picture_file(id, &format!("screen-{id}.png"));
                    file["width"] = w.into();
                    file["height"] = h.into();
                    files.push(file);
                }
                serve_channel(&fake, 3, 1, &Value::Array(files));
                let mut rt = opened(&fake, size, "channel-eval");
                rt.set_system_dark(dark);
                until(&mut rt, move |_| {
                    shapes[..count]
                        .iter()
                        .all(|s| super::super::image::loaded(KEPT, s.0))
                });
                rt.settle_all();
                rt.frame(1.0 / 60.0);
                crate::ui_tests::compare(
                    &mut rt,
                    &format!("channel-pictures-{shown}-{on}-{shade}"),
                );
            }
        }
    }
}
