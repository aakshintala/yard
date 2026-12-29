//! Files in a post: images drawn, opened full size, zoomed and read in tiles.

use super::*;

/// Thread 500: one post with an image, a document, and a removed and a missing file.
pub(crate) fn with_files(fake: &Fake) {
    fake.serve(
        "/api/topics/500",
        serde_json::json!({"id": 500, "title": "Files", "state": "open",
            "members": ["design"], "posts": [{
                "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                "text": "Here", "files": [
                    {"id": 7, "name": "wide.png", "kind": "png", "size": 3000, "width": 1600, "height": 800,
                     "removed": false, "missing": false},
                    {"id": 11, "name": "a.png", "kind": "png", "size": 300, "width": 100, "height": 100,
                     "removed": false, "missing": false},
                    {"id": 12, "name": "b.png", "kind": "png", "size": 300, "width": 100, "height": 100,
                     "removed": false, "missing": false},
                    {"id": 8, "name": "plan.pdf", "kind": "pdf", "size": 182_044, "width": null, "height": null,
                     "removed": false, "missing": false},
                    {"id": 9, "name": "old.txt", "kind": "text", "size": 10, "width": null, "height": null,
                     "removed": true, "missing": false},
                    {"id": 10, "name": "lost.zip", "kind": "zip", "size": 10, "width": null, "height": null,
                     "removed": false, "missing": true},
                ]}]})
        .to_string(),
    );
    fake.file(7, &png(1600, 800));
}

#[test]
fn a_post_draws_its_image_in_reserved_space_and_other_files_as_rows() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    let [_, _, w, h] = rect(&rt, "file-7");
    let post = rect(&rt, "body-1");
    assert!(
        w <= post[2] + 0.5 && h <= image::TALL,
        "no wider than the post: {w}x{h}"
    );
    assert!(
        (w / h - 2.0).abs() < 0.01,
        "its space is held from its size before it is read: {w}x{h}"
    );
    let (a, b) = (rect(&rt, "file-11"), rect(&rt, "file-12"));
    assert_eq!(
        (a[1], a[2], a[3]),
        (b[1], 100.0, 100.0),
        "small images share a row"
    );
    assert!(b[0] > a[0] + a[2]);
    assert!(a[1] > rect(&rt, "file-7")[1], "the wide one fills its own");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| image::loaded(&t.origin, 7))
    });
    let words = texts(&rt);
    for w in [
        "PDF",
        "plan.pdf",
        "182.0 KB",
        "old.txt was removed",
        "lost.zip is missing",
    ] {
        assert!(words.contains(&w.to_owned()), "{w}: {words:?}");
    }
    crate::ui_tests::tap(&mut rt, "file-8");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), [format!("{KEPT}/files/8")]);
}

/// Opens image 7 by a press and waits for its pixels.
pub(crate) fn image_open(rt: &mut Runtime<State>) {
    crate::ui_tests::tap(rt, "file-7");
    until(
        rt,
        |st| matches!(st.top(), Screen::Image(i) if image::full_loaded(&i.origin, i.id)),
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn zoomed(rt: &mut Runtime<State>) -> bool {
    read(
        rt,
        |st| matches!(st.top(), Screen::Image(i) if i.zoom.zoomed()),
    )
}

#[test]
fn an_image_opens_full_size_and_back_closes_it_on_the_phone_and_the_mac() {
    for (size, name) in [(PHONE, "image-390"), (WIDE, "image-1200")] {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, size, 500);
        image_open(&mut rt);
        assert_eq!(text_of(&rt, "image-name").as_deref(), Some("wide.png"));
        let full = rect(&rt, "image-full");
        assert!(
            full[2] > size.0 * 0.8 && full[2] <= size.0,
            "fitted to the width: {full:?}"
        );
        assert!(
            (full[2] / full[3] - 2.0).abs() < 0.01,
            "its shape kept: {full:?}"
        );
        #[cfg(target_os = "linux")]
        let name = format!("{name}-linux");
        #[cfg(target_os = "linux")]
        let name = name.as_str();
        compare(&mut rt, name);
        crate::ui_tests::tap(&mut rt, "back");
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!has(&rt, "image"));
        assert!(has(&rt, "file-7"));
    }
}

#[test]
fn the_back_swipe_closes_an_image() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    image_open(&mut rt);
    rt.touch(1, rune::TouchPhase::Started, 5.0, 320.0, 0.0);
    rt.touch(1, rune::TouchPhase::Moved, 105.0, 320.0, 0.4);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Moved, 205.0, 320.0, 0.8);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Ended, 205.0, 320.0, 1.0);
    rt.frame(0.2);
    until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
}

#[test]
fn a_pinch_zooms_an_image_and_the_scroll_wheel_does_not() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, WIDE, 500);
    image_open(&mut rt);
    let [x, y, w, h] = rect(&rt, "image-stage");
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    rt.wheel(cx, cy, -120.0);
    rt.frame(1.0 / 60.0);
    assert!(!zoomed(&mut rt), "the wheel does not zoom");
    rt.pointer_move(cx, cy);
    rt.magnify_event(rune::MagnifyEvent::new(0.5).at(w / 2.0, h / 2.0));
    rt.frame(1.0 / 60.0);
    assert!(zoomed(&mut rt), "a pinch does");
}

#[test]
fn two_fingers_pinch_and_drag_an_image_on_the_phone() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    image_open(&mut rt);
    let [x, y, w, h] = rect(&rt, "image-stage");
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    assert!(!zoomed(&mut rt));
    rt.touch(1, rune::TouchPhase::Started, cx - 40.0, cy, 0.0);
    rt.touch(2, rune::TouchPhase::Started, cx + 40.0, cy, 0.01);
    rt.touch(1, rune::TouchPhase::Moved, cx - 50.0, cy, 0.02);
    rt.touch(2, rune::TouchPhase::Moved, cx + 50.0, cy, 0.03);
    rt.frame(0.04);
    rt.touch(1, rune::TouchPhase::Moved, cx - 80.0, cy, 0.05);
    rt.touch(2, rune::TouchPhase::Moved, cx + 80.0, cy, 0.06);
    rt.frame(0.07);
    assert!(zoomed(&mut rt), "a spread of two fingers zooms");
    let before = rect(&rt, "image-full");
    rt.touch(1, rune::TouchPhase::Moved, cx - 50.0, cy + 20.0, 0.08);
    rt.touch(2, rune::TouchPhase::Moved, cx + 110.0, cy + 20.0, 0.09);
    rt.frame(0.4);
    let after = rect(&rt, "image-full");
    assert!(
        after[0] != before[0] || after[1] != before[1],
        "a drag pans: {before:?} to {after:?}"
    );
    rt.touch(2, rune::TouchPhase::Ended, cx + 110.0, cy + 20.0, 0.10);
    rt.touch(1, rune::TouchPhase::Ended, cx - 50.0, cy + 20.0, 0.11);
    rt.frame(0.4);
    crate::ui_tests::tap(&mut rt, "back");
    until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
}

#[test]
fn an_image_opens_with_every_pixel_it_has_up_to_the_texture_limit() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    // File 7 is 3000 pixels wide: more than a tile is read at, less than the limit.
    fake.file(7, &png(3000, 1500));
    let mut rt = opened(&fake, PHONE, 500);
    image_open(&mut rt);
    assert_eq!(image::full_size(KEPT, 7), Some((3000, 1500)));
    crate::ui_tests::tap(&mut rt, "back");
    until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        image::full_size(KEPT, 7),
        None,
        "it is let go when its screen closes"
    );
}

#[test]
fn a_picture_over_8192_a_side_is_read_and_scaled_down_as_a_tile_and_at_full_size() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    fake.file(7, &png(9000, 100));
    let mut rt = opened(&fake, PHONE, 500);
    until(&mut rt, |_| image::loaded(KEPT, 7));
    let (w, h) = image::tile_size(KEPT, 7).expect("the tile is read");
    assert!(
        w <= 1200 && w > 1000 && h < 20,
        "a tile scaled to its side: {w}x{h}"
    );
    image_open(&mut rt);
    let (w, h) = image::full_size(KEPT, 7).expect("the full-size image is read");
    assert!(
        w <= 8192 && w > 8000 && h < 100,
        "scaled to the texture limit: {w}x{h}"
    );
}

#[test]
fn tiles_that_land_after_they_are_asked_for_are_trimmed_to_the_budget_by_the_app() {
    let fake = Arc::new(Fake::console());
    // Sixteen pictures in one post, each read when it nears the screen: all are asked for in
    // one frame, while none has landed and so none holds a byte.
    let n = 16_u64;
    let files: Vec<_> = (0..n)
        .map(|i| {
            serde_json::json!({"id": 20 + i, "name": format!("p{i}.png"), "kind": "png",
                "size": 3000, "width": 100, "height": 100, "removed": false, "missing": false})
        })
        .collect();
    fake.serve(
        "/api/topics/501",
        serde_json::json!({"id": 501, "title": "Many", "state": "open",
            "members": ["design"], "posts": [{
                "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                "text": "Here", "files": files}]})
        .to_string(),
    );
    let big = png(2048, 2048);
    for i in 0..n {
        fake.file(20 + i, &big);
    }
    let mut rt = opened(&fake, PHONE, 501);
    // The last asked for is the newest, so it stays.
    until(&mut rt, |_| image::loaded(KEPT, 20 + n - 1));
    // Each landing queues a trim run on a later frame, and the others may land after the
    // newest. A tile still being read holds no bytes, so the first trim can bring the bytes
    // under the budget while others are in flight; one that lands then is over the budget
    // until its own trim runs (t-1233). Wait until no held tile is being read, so none can land
    // later, and the bytes are within the budget; assert on what that wait saw.
    let seen = std::cell::Cell::new((0, 0));
    crate::ui_tests::until_within(&mut rt, std::time::Duration::from_secs(60), |_| {
        // Count the reads first: with none left, no landing can fall between the two
        // observations, so the bytes read next include every landing.
        let none_reading = image::reading() == 0;
        let (held, bytes) = image::held();
        seen.set((held, bytes));
        none_reading && held < n as usize && bytes <= image::TILE_BYTES
    });
    let (held, bytes) = seen.get();
    assert!(
        held < n as usize,
        "the oldest are let go as the rest land: {held} held"
    );
    assert!(bytes <= image::TILE_BYTES, "{bytes} bytes held");
}

#[test]
fn a_tile_that_failed_is_read_again_when_it_nears_the_screen() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    // The fake holds no bytes for file 12: the tile's read fails, as it does offline.
    until(&mut rt, |_| image::tile_failed(KEPT, 12));
    assert!(!image::loaded(KEPT, 12));
    fake.file(12, &png(100, 100));
    // It nears the screen again.
    rt.update(|st, _| image::want(st, KEPT, 12));
    until(&mut rt, |_| image::loaded(KEPT, 12));
    assert!(!image::tile_failed(KEPT, 12));
}

#[test]
fn an_image_that_cannot_be_read_says_so_and_retry_reads_it_again() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, PHONE, 500);
    // The fake holds no bytes for file 12: the read fails, as it does offline.
    crate::ui_tests::tap(&mut rt, "file-12");
    until(&mut rt, |_| image::full_failed(KEPT, 12));
    assert!(has(&rt, "image-failed"), "the screen says so");
    assert!(!has(&rt, "image-loading"));
    crate::ui::icons::assert_glyph(&rt, "image-retry", "Retry");
    fake.file(12, &png(100, 100));
    crate::ui_tests::tap(&mut rt, "image-retry");
    until(&mut rt, |_| image::full_loaded(KEPT, 12));
    assert!(has(&rt, "image-full"));
    assert!(!has(&rt, "image-failed"));
}

#[test]
fn a_file_sent_before_a_reply_with_no_answer_is_uploaded_again_when_sent_a_day_later() {
    static CLOCK: std::sync::atomic::AtomicI64 =
        std::sync::atomic::AtomicI64::new(crate::ui_tests::NOW);
    let fake = Arc::new(Fake::console());
    let mut rt = crate::ui_tests::runtime_on(&fake, kept(KEPT), PHONE, || {
        CLOCK.load(std::sync::atomic::Ordering::SeqCst)
    });
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    paste_image(&mut rt);
    type_reply(&mut rt, "Yes");
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics/10/reply",
        "/api/topics/10",
        with_owner_files("Yes", None),
    );
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing)
        })
    });
    assert_eq!(fake.uploads().len(), 1);
    // The post is not there, so the draft is sent again; the hour its file's id lasts is over.
    CLOCK.store(
        crate::ui_tests::NOW + crate::ui_tests::DAY,
        std::sync::atomic::Ordering::SeqCst,
    );
    fake.answer_writes(200, r#"{"ok":true}"#);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        sent_back(st) && shown(st).is_some_and(|t| t.files.is_empty())
    });
    assert_eq!(
        fake.uploads().len(),
        2,
        "the file goes up again from its copy"
    );
    assert!(
        files_sent(&fake)
            .last()
            .is_some_and(|f| f.as_array().is_some_and(|a| a.len() == 1)),
        "the retried image went with the post"
    );
}

#[test]
fn a_file_whose_copy_cannot_be_kept_is_not_attached_and_the_owner_is_told() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-nocopy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A file where the folder of copies belongs: it cannot be made.
    std::fs::write(dir.join("attached"), b"in the way").unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    paste_image(&mut rt);
    assert!(
        !has(&rt, "chip-0"),
        "a file that would not survive a restart is not shown as attached"
    );
    assert!(texts(&rt).contains(&"Could not keep pasted-1.png on this device.".to_owned()));
    assert_eq!(
        read(&mut rt, |st| crate::prefs::get::<serde_json::Value>(
            &st.prefs,
            &attach::key(&draft_key(KEPT, 10))
        )),
        None
    );
    std::fs::remove_dir_all(&dir).ok();
}
