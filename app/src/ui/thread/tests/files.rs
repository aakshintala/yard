//! Files on a reply (ticket 21; Amendment D-320-1): pasting, uploads, chips and thumbnails.

use super::*;

/// A file of `n` bytes in a folder of its own, named `name`.
fn on_disk(tag: &str, name: &str, n: usize) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-attach-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, vec![7_u8; n]).unwrap();
    path
}

#[test]
fn pasted_images_are_named_in_turn_and_upload_only_on_send_before_the_reply() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    paste_image(&mut rt);
    assert_eq!(
        attach::thumb::named(&rt, 0).as_deref(),
        Some("Image, pasted-1.png")
    );
    assert_eq!(
        attach::thumb::named(&rt, 1).as_deref(),
        Some("Image, pasted-2.png")
    );
    assert!(fake.uploads().is_empty(), "nothing goes until Send");
    assert!(writes(&fake, 10, "reply").is_empty());
    type_reply(&mut rt, "See");
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, sent_back);
    let names: Vec<_> = fake
        .uploads()
        .into_iter()
        .map(|(url, name, _)| (url, name))
        .collect();
    let url = format!("{KEPT}/api/files?unnamed=1");
    assert_eq!(
        names,
        [
            (url.clone(), "pasted-1.png".to_owned()),
            (url, "pasted-2.png".to_owned())
        ]
    );
    assert_eq!(writes(&fake, 10, "reply")[0]["text"], "See");
    assert_eq!(
        files_sent(&fake),
        [serde_json::json!([101, 102])],
        "one post, once"
    );
    assert!(!has(&rt, "chip-0"), "the files leave the draft once sent");
    assert_eq!(
        read(&mut rt, |st| crate::prefs::get::<serde_json::Value>(
            &st.prefs,
            &attach::key(&draft_key(KEPT, 10))
        )),
        None
    );
}

#[test]
fn a_reply_of_files_alone_sends_with_blank_text() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, sent_back);
    assert_eq!(writes(&fake, 10, "reply")[0]["text"], "");
    assert_eq!(files_sent(&fake), [serde_json::json!([101])]);
}

#[cfg(target_os = "linux")]
#[test]
fn picker_failure_is_a_plain_notice() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    crate::ui::phone_box::tests::pick_file(&mut rt);
    rt.core_mut()
        .refuse_file_dialog("missing native-file-dialog feature");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
        Some("Couldn't open the file picker.")
    );
}

#[test]
fn a_picked_file_shows_its_upload_s_progress_on_its_chip() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    crate::ui::phone_box::tests::pick_file(&mut rt);
    assert!(rt.file_dialog().is_some(), "the picker is up");
    let path = on_disk("progress", "plan.pdf", 1000);
    rt.resolve_file_dialog_files(Some(vec![path.clone()]))
        .unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(text_of(&rt, "chip-name-0").as_deref(), Some("plan.pdf"));
    assert_eq!(text_of(&rt, "chip-status-0").as_deref(), Some("1.0 KB"));
    fake.hold_uploads();
    crate::ui_tests::tap(&mut rt, "send");
    // The fake holds the upload half sent: block until it says so, then one frame draws it.
    fake.wait_for_half_sent();
    rt.frame(1.0 / 60.0);
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().files[0].up()),
        attach::Up::Going(500)
    );
    assert_eq!(
        text_of(&rt, "chip-status-0").as_deref(),
        Some("Uploading 50%")
    );
    assert!(
        writes(&fake, 10, "reply").is_empty(),
        "the post waits for its files"
    );
    fake.release_uploads();
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn an_answer_carries_the_files_attached_in_the_reply_box() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    crate::ui_tests::tap(&mut rt, "pick-18-A");
    rt.frame(1.0 / 60.0);
    // The note is the card's own (t-1166); the files still come from the reply box.
    crate::ui_tests::tap(&mut rt, "add-note-18");
    rt.frame(1.0 / 60.0);
    for c in "See the picture".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    crate::ui_tests::tap(&mut rt, "send-answer-18");
    until(&mut rt, sent_back);
    let answers: Vec<serde_json::Value> = fake
        .written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with("/api/questions/18/answer"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect();
    assert_eq!(
        answers,
        [serde_json::json!({"option": "A", "text": "See the picture", "files": [101]})]
    );
    assert!(
        writes(&fake, 10, "reply").is_empty(),
        "no plain reply went with it"
    );
    assert_eq!(fake.uploads().len(), 1);
}

#[test]
fn a_close_with_note_carries_the_files_attached_in_the_reply_box() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    crate::ui_tests::tap(&mut rt, "add-note-18");
    rt.frame(1.0 / 60.0);
    for c in "See the picture".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    crate::ui_tests::tap(&mut rt, "close-note-18");
    until(&mut rt, sent_back);
    let closes: Vec<serde_json::Value> = fake
        .written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with("/api/questions/18/close"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect();
    assert_eq!(
        closes,
        [serde_json::json!({"text": "See the picture", "files": [101]})]
    );
    assert!(!has(&rt, "chip-0"), "the files left with the note");
}

#[test]
fn a_failed_upload_keeps_the_post_unsent_and_its_chip_offers_retry() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    type_reply(&mut rt, "See");
    fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, sent_back);
    assert_eq!(
        text_of(&rt, "chip-status-0").as_deref(),
        Some("Not sent: this file is too large for Yard")
    );
    assert!(has(&rt, "chip-retry-0"));
    assert!(
        writes(&fake, 10, "reply").is_empty(),
        "no post without its files"
    );
    assert_eq!(draft_text(&mut rt), "See");
    fake.answer_uploads(None);
    crate::ui_tests::tap(&mut rt, "chip-retry-0");
    until(&mut rt, |st| {
        sent_back(st) && shown(st).is_some_and(|t| t.draft.text.is_empty())
    });
    assert_eq!(fake.uploads().len(), 2, "the failed upload and its retry");
    assert_eq!(files_sent(&fake), [serde_json::json!([102])]);
}

#[test]
fn a_draft_s_files_are_kept_on_the_device_and_sent_after_a_relaunch_a_day_later() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-thread-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    paste_image(&mut rt);
    type_reply(&mut rt, "Later");
    drop(rt);
    let copies: Vec<_> = std::fs::read_dir(dir.join("attached")).unwrap().collect();
    assert_eq!(copies.len(), 1, "a copy is kept beside the settings");
    let mut rt = crate::ui_tests::runtime_on(&fake, rune::prefs::Prefs::at(&file), PHONE, || {
        crate::ui_tests::NOW + crate::ui_tests::DAY
    });
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(draft_text(&mut rt), "Later");
    assert_eq!(
        attach::thumb::named(&rt, 0).as_deref(),
        Some("Image, pasted-1.png")
    );
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        sent_back(st) && shown(st).is_some_and(|t| t.files.is_empty())
    });
    assert_eq!(
        fake.uploads()[0].2,
        png(4, 4),
        "the copy on the device is what goes"
    );
    assert_eq!(files_sent(&fake), [serde_json::json!([101])]);
    assert_eq!(
        std::fs::read_dir(dir.join("attached")).unwrap().count(),
        0,
        "and it is gone once sent"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Whether the `i`th file of the open thread's draft has its thumbnail decoded.
fn thumb_ready(st: &State, i: usize) -> bool {
    shown(st)
        .and_then(|t| t.files.get(i))
        .is_some_and(|a| matches!(attach::thumb::of(a), attach::thumb::Thumb::Ready(_)))
}

/// Whether the `i`th file of the open thread's draft is known not to decode.
fn thumb_not(st: &State, i: usize) -> bool {
    shown(st)
        .and_then(|t| t.files.get(i))
        .is_some_and(|a| matches!(attach::thumb::of(a), attach::thumb::Thumb::Not))
}

/// The colours drawn in the `i`th chip's thumbnail: `bg=… ink=…`.
fn thumb_colours(rt: &mut Runtime<State>, i: usize) -> String {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let screen = rect(rt, "kit-root");
    let at = rect(rt, &format!("chip-thumb-{i}"));
    // Inside its border and clear of its rounded corners.
    let at = [at[0] + 6.0, at[1] + 6.0, at[2] - 12.0, at[3] - 12.0];
    let (w, h, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .unwrap()
        .to_rgba()
        .unwrap();
    crate::ui_tests::colours(w, h, &rgba, w as f32 / screen[2], at)
}

/// The tooltip of the element keyed `key`.
fn help_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.help)
}

/// The pasted 4 by 4 image, `png(4, 4)`, as `colours` reads it: dark blue throughout.
const PASTED_INK: &str = "bg=#000080";

#[test]
fn a_pasted_image_draws_a_thumbnail_a_pdf_its_name_and_a_restored_draft_the_thumbnail_again() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-thread-thumbs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let start = |prefs| {
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        rt
    };
    let mut rt = start(prefs);
    paste_image(&mut rt);
    until(&mut rt, |st| thumb_ready(st, 0));
    assert_eq!(
        attach::thumb::named(&rt, 0).as_deref(),
        Some("Image, pasted-1.png")
    );
    assert_eq!(
        help_of(&rt, "chip-thumb-0").as_deref(),
        Some("pasted-1.png"),
        "its tooltip is its name"
    );
    assert!(
        !texts(&rt).contains(&"pasted-1.png".to_owned()),
        "no name is written"
    );
    assert_eq!(rect(&rt, "chip-thumb-0")[2..], [attach::thumb::SIDE; 2]);
    let drawn = thumb_colours(&mut rt, 0);
    assert!(
        drawn.starts_with(PASTED_INK),
        "the image's pixels fill the square: {drawn}"
    );
    let remove = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("chip-remove-0"))
        .unwrap();
    assert_eq!(
        remove.accessible_name.as_deref(),
        Some("Remove pasted-1.png")
    );
    let (square, x) = (rect(&rt, "chip-thumb-0"), remove.rect);
    let corner = [square[0] + square[2], square[1]];
    assert!(
        x[0] < corner[0] && corner[0] < x[0] + x[2] && x[1] <= corner[1] && corner[1] < x[1] + x[3],
        "{x:?} holds the corner {corner:?}"
    );
    crate::ui::phone_box::tests::pick_file(&mut rt);
    let path = on_disk("thumbs", "plan.pdf", 1000);
    rt.resolve_file_dialog_files(Some(vec![path.clone()]))
        .unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("plan.pdf"));
    assert!(
        !has(&rt, "chip-thumb-1"),
        "a PDF keeps the chip with its name"
    );
    drop(rt);
    let mut rt = start(rune::prefs::Prefs::at(&file));
    until(&mut rt, |st| thumb_ready(st, 0));
    assert_eq!(
        attach::thumb::named(&rt, 0).as_deref(),
        Some("Image, pasted-1.png")
    );
    assert!(
        thumb_colours(&mut rt, 0).starts_with(PASTED_INK),
        "the restored draft draws it again"
    );
    assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("plan.pdf"));
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
    std::fs::remove_dir_all(&dir).ok();
}

/// A 24 by 4 PNG in three bands of 8 pixels: red, green, blue.
fn banded_png() -> Vec<u8> {
    let img = ::image::RgbaImage::from_fn(24, 4, |x, _| match x / 8 {
        0 => ::image::Rgba([255, 0, 0, 255]),
        1 => ::image::Rgba([0, 255, 0, 255]),
        _ => ::image::Rgba([0, 0, 255, 255]),
    });
    let mut out = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, ::image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[test]
fn a_wide_image_is_cropped_to_fill_its_square_not_stretched_or_fitted() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_png(&mut rt, banded_png());
    until(&mut rt, |st| thumb_ready(st, 0));
    // Cropped to fill, only the middle band reaches the square; stretched, all three would,
    // and fitted, the background would show above and below.
    let drawn = thumb_colours(&mut rt, 0);
    assert!(
        drawn.starts_with("bg=#00e000"),
        "the green band fills the square: {drawn}"
    );
    assert!(
        !drawn.contains("#e00000") && !drawn.contains("#0000e0"),
        "no red or blue band reaches it: {drawn}"
    );
}

#[test]
fn an_image_upload_draws_its_progress_and_a_failed_one_its_retry_over_the_thumbnail() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    until(&mut rt, |st| thumb_ready(st, 0));
    fake.hold_uploads();
    crate::ui_tests::tap(&mut rt, "send");
    fake.wait_for_half_sent();
    rt.frame(1.0 / 60.0);
    assert_eq!(
        text_of(&rt, "chip-status-0").as_deref(),
        Some("Uploading 49%")
    );
    assert!(
        !has(&rt, "chip-name-0"),
        "the thumbnail stands, not the name chip"
    );
    let (square, status) = (rect(&rt, "chip-thumb-0"), rect(&rt, "chip-status-0"));
    assert!(
        status[0] >= square[0] && status[0] + status[2] <= square[0] + square[2],
        "{status:?} in {square:?}"
    );
    assert!(
        status[1] >= square[1] && status[1] + status[3] <= square[1] + square[3] + 0.5,
        "{status:?} in {square:?}"
    );
    // The label wraps onto a second line in the narrow square, so its percentage is not cut.
    assert!(
        status[3] > 20.0,
        "the status wraps rather than truncates: {status:?}"
    );
    fake.release_uploads();
    until(&mut rt, sent_back);
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    until(&mut rt, |st| thumb_ready(st, 0));
    fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, sent_back);
    assert!(has(&rt, "chip-thumb-0") && has(&rt, "chip-status-0") && has(&rt, "chip-retry-0"));
    assert!(!has(&rt, "chip-name-0"));
    fake.answer_uploads(None);
    crate::ui_tests::tap(&mut rt, "chip-retry-0");
    until(&mut rt, |st| {
        sent_back(st) && shown(st).is_some_and(|t| t.draft.text.is_empty())
    });
    assert!(
        files_sent(&fake)
            .last()
            .is_some_and(|f| f.as_array().is_some_and(|a| a.len() == 1)),
        "the retried image went with the post"
    );
}

#[test]
fn an_image_that_cannot_be_decoded_or_whose_copy_is_gone_keeps_the_chip_with_its_name() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-thread-thumbs-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    rt.update(|st, tx| {
        attach::add(
            st,
            attach::Target::Reply(10),
            vec![("broken.heic".into(), b"not an image".to_vec())],
            tx,
        )
    });
    paste_image(&mut rt);
    until(&mut rt, |st| thumb_ready(st, 1) && thumb_not(st, 0));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        text_of(&rt, "chip-name-0").as_deref(),
        Some("broken.heic"),
        "what failed is named"
    );
    assert!(!has(&rt, "chip-thumb-0"));
    drop(rt);
    // The pasted image's copy is lost before the draft is restored.
    let copies: Vec<_> = std::fs::read_dir(dir.join("attached"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    copies.iter().for_each(|c| std::fs::remove_file(c).unwrap());
    let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.files.len() == 2 && t.idle())
    });
    until(&mut rt, |st| thumb_not(st, 1));
    rt.frame(1.0 / 60.0);
    assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("pasted-1.png"));
    assert!(!has(&rt, "chip-thumb-1"), "a gone copy shows its name");
    std::fs::remove_dir_all(&dir).ok();
}

/// Sends "Yes" with a pasted image and no answer, the thread then reading `after`.
fn unanswered_with_a_file(after: String) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    type_reply(&mut rt, "Yes");
    fake.lose_writes(true);
    fake.after_write("POST /api/topics/10/reply", "/api/topics/10", after);
    crate::ui_tests::tap(&mut rt, "send");
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| {
            t.idle() && !t.sending && t.unsure.as_ref().is_none_or(|u| u.check != Check::Reading)
        })
    });
    (fake, rt)
}

#[test]
fn a_reply_with_files_and_no_answer_is_found_by_its_text_and_its_files() {
    let (fake, mut rt) = unanswered_with_a_file(with_owner_files("Yes", Some(101)));
    assert!(read(&mut rt, |st| shown(st).unwrap().unsure.is_none()));
    assert_eq!(
        draft_text(&mut rt),
        "",
        "the post is there: the draft is done with"
    );
    assert!(!has(&rt, "chip-0"), "and so are its files");
    assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
}

#[test]
fn a_post_with_the_same_words_and_not_the_same_files_is_not_the_reply() {
    let (_, mut rt) = unanswered_with_a_file(with_owner_files("Yes", None));
    assert!(read(&mut rt, |st| shown(st)
        .unwrap()
        .unsure
        .as_ref()
        .is_some_and(|u| u.check == Check::Missing)));
    assert_eq!(draft_text(&mut rt), "Yes");
    assert!(has(&rt, "chip-0"));
}
