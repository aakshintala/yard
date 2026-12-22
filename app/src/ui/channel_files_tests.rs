//! A thread's entry draws its root's files as the open thread draws them on the root (t-775):
//! an image within the entry's width that holds its space and opens at full size on a press, and
//! a row for any other kind.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::{Read, Screen, State, home};
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, WIDE, has, home_settled, kept, rect, runtime, texts, until};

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
        fake.file(5, &crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png));
        let mut rt = coordinator(&fake, size);
        // Thread 90's root holds image 5, 600 by 800.
        assert!(has(&rt, "file-5"), "{size:?}: the root's image is drawn");
        let [x, y, w, h] = rect(&rt, "file-5");
        let entry = rect(&rt, "entry-90");
        assert!(x >= entry[0] && x + w <= entry[0] + entry[2] + 0.5, "{size:?}: within the entry");
        assert!(y >= entry[1] && y + h <= entry[1] + entry[3] + 0.5, "{size:?}: its space is held");
        assert!(h <= super::super::image::TALL + 0.5, "{size:?}: {w}x{h}");
        assert!((w / h - 0.75).abs() < 0.01, "{size:?}: held from its size: {w}x{h}");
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
