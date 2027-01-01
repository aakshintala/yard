//! The opt-in page inspection window. It reads checked files, or bundled samples in an
//! explicitly built inspection copy; the ordinary app does not enter this window.

mod measure;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use rune::{App, AppSpec, Cx, El, ScrollPos, ScrollSpec, Tx, col, text};

use measure::Measure;

use super::page::PageView;
use crate::client::page::check;
use crate::flags::PageSource;
use crate::profile::Zone;

struct Viewer {
    pages: Vec<Entry>,
    zone: Zone,
    measure: Option<Rc<RefCell<Measure>>>,
    reach: Rc<Cell<ScrollPos>>,
}

enum Entry {
    Page(Box<PageView>),
    Error(String),
}

impl Viewer {
    fn load(source: &PageSource, zone: Zone) -> Self {
        let pages: Vec<Entry> = match source {
            PageSource::File(path) => vec![read(path)],
            PageSource::Folder(path) => match std::fs::read_dir(path) {
                Ok(entries) => {
                    let mut paths = Vec::new();
                    let mut errors = Vec::new();
                    for entry in entries {
                        match entry {
                            Ok(entry) => {
                                let p = entry.path();
                                if p.extension().is_some_and(|e| e == "json") {
                                    paths.push(p);
                                }
                            }
                            Err(e) => errors.push(Entry::Error(format!("{}: {e}", path.display()))),
                        }
                    }
                    paths.sort();
                    errors.extend(paths.iter().map(|p| read(p)));
                    if errors.is_empty() {
                        vec![Entry::Error("No JSON pages in this folder".into())]
                    } else {
                        errors
                    }
                }
                Err(e) => vec![Entry::Error(format!("{}: {e}", path.display()))],
            },
            PageSource::Samples => {
                let samples = [
                    ("report.json", include_str!("../fixtures/pages/report.json")),
                    (
                        "spending.json",
                        include_str!("../fixtures/pages/spending.json"),
                    ),
                ];
                // An inspection run may repeat the same fixtures to measure a ten-page list,
                // or draw none to measure its window's baseline.
                let count = std::env::var("YARD_PAGE_COUNT")
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| *n <= 100)
                    .unwrap_or(samples.len());
                let start = std::env::var("YARD_PAGE_START")
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0)
                    % samples.len();
                (0..count)
                    .map(|i| {
                        let (name, data) = samples[(start + i) % samples.len()];
                        checked(name, data.as_bytes())
                    })
                    .collect()
            }
        };
        Self::new(pages, zone)
    }

    fn new(mut pages: Vec<Entry>, zone: Zone) -> Self {
        for (i, entry) in pages.iter_mut().enumerate() {
            if let Entry::Page(page) = entry {
                page.set_root(format!("page-viewer.{i}"));
            }
        }
        Self {
            pages,
            zone,
            measure: None,
            reach: Rc::default(),
        }
    }
}

fn checked(name: &str, data: &[u8]) -> Entry {
    match check(data) {
        Ok(page) => Entry::Page(Box::new(PageView::new(page))),
        Err(e) => Entry::Error(format!("{name}: {e}")),
    }
}

fn read(path: &Path) -> Entry {
    match std::fs::read(path) {
        Ok(data) => checked(&path.display().to_string(), &data),
        Err(e) => Entry::Error(format!("{}: {e}", path.display())),
    }
}

fn page(s: &Viewer, i: usize) -> &PageView {
    match &s.pages[i] {
        Entry::Page(p) => p,
        Entry::Error(_) => unreachable!(),
    }
}
fn page_mut(s: &mut Viewer, i: usize) -> &mut PageView {
    match &mut s.pages[i] {
        Entry::Page(p) => p,
        Entry::Error(_) => unreachable!(),
    }
}

fn getter<F>(f: F) -> F
where
    F: for<'a> Fn(&'a Viewer) -> &'a PageView,
{
    f
}
fn getter_mut<F>(f: F) -> F
where
    F: for<'a> Fn(&'a mut Viewer) -> &'a mut PageView,
{
    f
}

fn view(s: &Viewer, cx: &mut Cx<Viewer>) -> El {
    #[cfg(target_os = "ios")]
    let first_view = s
        .measure
        .as_ref()
        .is_some_and(|m| m.borrow_mut().view_start());
    let k = super::theme::kit(cx.system_dark());
    let (w, h) = cx.window_size();
    let [top, right, bottom, left] = cx.safe_area();
    let width = (w - left - right - 32.0).max(0.0);
    let mut body = col().w_full().min_w(0.0).gap(32.0).padding(16.0);
    let mut layers = Vec::new();
    for (i, entry) in s.pages.iter().enumerate() {
        match entry {
            Entry::Page(_) => {
                let get = getter(move |s: &Viewer| page(s, i));
                let get_mut = getter_mut(move |s: &mut Viewer| page_mut(s, i));
                body = body.child(PageView::view(
                    s, get, get_mut, &k, width, s.zone, None, true, true,
                ));
                if let Some(full) =
                    PageView::full_screen(s, get, get_mut, &k, (w, h), [top, right, bottom, left])
                {
                    layers.push(full);
                }
            }
            Entry::Error(error) => {
                body = body.child(text(error.clone()).wrap().color(k.c.text_base))
            }
        }
    }
    let reach = Rc::clone(&s.reach);
    let scroll = col()
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .pt(top)
        .pb(bottom)
        .scroll(ScrollSpec::default())
        .key("page-viewer.scroll")
        .on_scroll_offset(move |pos| reach.set(pos))
        .child(body);
    let root = rune_kit::root(scroll, layers);
    #[cfg(target_os = "ios")]
    if first_view {
        if let Some(m) = &s.measure {
            m.borrow().milestone("view_end");
        }
    }
    root
}

fn poll(s: &mut Viewer, now: f64, tx: &mut Tx) -> bool {
    let Some(measure) = &s.measure else {
        return false;
    };
    let mut m = measure.borrow_mut();
    if !m.active() {
        return false;
    }
    #[cfg(target_os = "ios")]
    m.poll_frame(s.reach.get());
    if !m.active() {
        return false;
    }
    if let Some(y) = m.take_target() {
        tx.scroll_to_instant("page-viewer.scroll", 0.0, y);
    }
    // A paced request, not a busy loop. Includes timer/vsync scheduling in the intervals.
    tx.wake_at(now + 1.0 / 60.0);
    true
}

/// Runs the inspection window instead of the ordinary app.
pub fn run(source: PageSource, device: super::Device) {
    let measuring = std::env::var("YARD_PAGE_MEASURE").is_ok_and(|s| s == "1");
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if measuring {
        std::thread::spawn(|| {
            use std::time::Duration;
            let remaining = crate::platform::process_start::process_start()
                .and_then(|start| start.elapsed().ok())
                .and_then(|elapsed| Duration::from_secs(15).checked_sub(elapsed));
            let bytes = remaining.and_then(|delay| {
                std::thread::sleep(delay);
                crate::platform::device::resident_bytes()
            });
            eprintln!(
                "yard-page-measure {}",
                serde_json::json!({"event": "memory", "bytes": bytes})
            );
        });
    }
    let spec = AppSpec::<Viewer> {
        poll: Some(poll),
        ..AppSpec::new("Page viewer", (1100.0, 720.0), || unreachable!(), view)
    };
    let meter = measuring.then(|| Rc::new(RefCell::new(Measure::new(false))));
    let reach = Rc::new(Cell::new(ScrollPos::default()));
    let init_meter = meter.clone();
    let init_reach = Rc::clone(&reach);
    let app = App::new(spec).init(move || {
        // Start before any file reading, validation or PageView construction.
        if let Some(m) = &init_meter {
            *m.borrow_mut() = Measure::new(false);
        }
        let mut viewer = Viewer::load(&source, device.zone);
        #[cfg(target_os = "ios")]
        if let Some(m) = &init_meter {
            m.borrow().milestone("load_end");
        }
        if let Some(m) = &init_meter {
            m.borrow_mut().set_scrolling(viewer.pages.len() == 10);
        }
        viewer.measure = init_meter;
        viewer.reach = init_reach;
        viewer
    });
    let app = if let Some(m) = meter {
        #[cfg(target_os = "ios")]
        {
            app.on_ready(move |window| {
                window.set_keep_awake(true);
                m.borrow_mut().ready();
            })
        }
        #[cfg(not(target_os = "ios"))]
        {
            app.on_ready(|window| window.set_keep_awake(true))
                .on_frame_drawn(move |_| m.borrow_mut().drawn(reach.get()))
        }
    } else {
        app
    };
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Env;

    fn zone(ms: i64) -> rune::LocalTime {
        rune::LocalTime::at_offset(ms, 0)
    }

    #[test]
    fn a_folder_draws_good_files_and_refuses_bad_ones() {
        let dir = std::env::temp_dir().join(format!("yard-page-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.json"),
            br#"{"v":1,"title":"Folder page","parts":[]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("b.json"), b"bad").unwrap();
        std::fs::write(dir.join("ignore.txt"), b"ignored").unwrap();
        let loaded = Viewer::load(&PageSource::Folder(dir.clone()), zone);
        assert!(
            matches!(&loaded.pages[..], [Entry::Page(_), Entry::Error(e)] if e.contains("b.json"))
        );
        assert!(matches!(
            Viewer::load(&PageSource::File(dir.join("a.json")), zone)
                .pages
                .as_slice(),
            [Entry::Page(_)]
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folds_in_a_list_change_only_the_page_pressed() {
        let sample = |title: &str, inner: &str| {
            format!(
                r#"{{"v":1,"title":"{title}","parts":[{{"type":"fold","id":"f","title":"{title} details","parts":[{{"type":"text","text":"{inner}"}}]}}]}}"#
            )
        };
        let viewer = Viewer::new(
            vec![
                checked("one", sample("First", "first body").as_bytes()),
                checked("two", sample("Second", "second body").as_bytes()),
            ],
            zone,
        );
        let spec = AppSpec::<Viewer>::new("Page viewer", (1100.0, 720.0), || unreachable!(), view);
        let mut rt = App::new(spec)
            .init(move || viewer)
            .headless_runtime((1100.0, 720.0), Env::new(false, 2.0));
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let keys: Vec<_> = rt.elements().into_iter().filter_map(|e| e.key).collect();
        assert!(keys.iter().any(|k| k == "page-viewer.0.0"));
        assert!(keys.iter().any(|k| k == "page-viewer.1.0"));
        rt.click_by_role("button", "Second details");
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let seen = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(seen.contains("second body"), "{seen}");
        assert!(!seen.contains("first body"), "{seen}");
    }

    #[test]
    fn background_covers_the_window_in_both_system_themes() {
        for (dark, expected) in [(false, [255, 255, 255, 255]), (true, [4, 4, 4, 255])] {
            for entries in 0..3 {
                let pages = match entries {
                    0 => vec![],
                    1 => vec![checked("page", br#"{"v":1,"title":"Page","parts":[]}"#)],
                    _ => vec![Entry::Error("bad page".into())],
                };
                let viewer = Viewer::new(pages, zone);
                let spec =
                    AppSpec::<Viewer>::new("Page viewer", (390.0, 844.0), || unreachable!(), view);
                let mut rt = App::new(spec)
                    .init(move || viewer)
                    .headless_runtime((390.0, 844.0), Env::new(dark, 1.0));
                rt.set_safe_area([44.0, 10.0, 34.0, 10.0]);
                for _ in 0..20 {
                    rt.frame(1.0 / 60.0);
                }
                let (w, h, pixels) = rt
                    .capture_subtree_pixels("kit-root")
                    .unwrap()
                    .to_rgba()
                    .unwrap();
                for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                    let i = ((y * w + x) * 4) as usize;
                    assert_eq!(
                        &pixels[i..i + 4],
                        &expected,
                        "dark={dark}, entries={entries}, at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn samples_and_errors_are_shown_without_opening_the_app() {
        let mut viewer = Viewer::load(&PageSource::Samples, zone);
        assert_eq!(viewer.pages.len(), 2);
        assert!(
            viewer.pages.iter().all(|p| matches!(p, Entry::Page(_))),
            "a bundled sample was refused"
        );
        viewer.pages.push(checked("bad.json", b"not json"));
        let spec = AppSpec::<Viewer>::new("Page viewer", (390.0, 844.0), || unreachable!(), view);
        let app = App::new(spec).init(move || viewer);
        let mut rt = app.headless_runtime((390.0, 844.0), Env::new(false, 2.0));
        for _ in 0..60 {
            if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
                break;
            }
        }
        let shown = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("Weekly delivery report"), "{shown}");
        assert!(shown.contains("bad.json"), "{shown}");
    }
}
