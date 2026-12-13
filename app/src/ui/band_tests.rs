//! The band at the top of the Mac's window that holds its close, minimise and zoom buttons:
//! nothing is drawn under them (t-430), and the full-size image keeps them over it (D-430-1).

use std::sync::Arc;

use rune::Chrome;

use super::thread::tests::{image_open, opened, with_files};
use crate::fixtures::Fake;
use crate::ui_tests::{PHONE, WIDE, has, home_ready, rect};

/// Whether two rectangles, `[x, y, w, h]`, share any point.
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[test]
fn the_mac_keeps_an_empty_band_over_every_screen_and_the_phone_does_not() {
    for size in [(600.0, 800.0), WIDE] {
        let rt = home_ready(size);
        assert_eq!(
            rect(&rt, "window-band"),
            [0.0, 0.0, size.0, 28.0],
            "at {size:?}"
        );
        let [_, y, _, _] = rect(&rt, "home-title");
        assert!(y >= 28.0, "home-title top {y} is in the band at {size:?}");
        let lights = Chrome::DEFAULT
            .traffic_light_rects()
            .expect("the Mac's buttons");
        for e in rt.elements() {
            let key = e.key.as_deref().unwrap_or("");
            if key == "window-band" || e.text.is_none() {
                continue;
            }
            for l in lights {
                assert!(
                    !overlap(e.rect, l),
                    "{key:?} {:?} is under the buttons at {size:?}",
                    e.rect
                );
            }
        }
    }
    let rt = home_ready(PHONE);
    assert!(!has(&rt, "window-band"));
}

#[test]
fn the_mac_image_screen_keeps_its_close_control_clear_of_the_window_controls() {
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, WIDE, 500);
    image_open(&mut rt);
    assert!(
        !has(&rt, "window-band"),
        "the image covers the whole window"
    );
    assert_eq!(rect(&rt, "image-bar")[1], 0.0);
    let back = rect(&rt, "back");
    for l in Chrome::DEFAULT
        .traffic_light_rects()
        .expect("the Mac's buttons")
    {
        assert!(
            !overlap(back, l),
            "back {back:?} is under the button at {l:?}"
        );
    }
}
