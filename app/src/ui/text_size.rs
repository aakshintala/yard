//! The app's own text size (app.md, Text size): seven steps that multiply the device's size, 115%
//! on the Mac and 100% on iPhone at first. The step is kept in the device's settings, never sent
//! to `yardd`. Settings' "Text size" row and the Mac's menu move it a step at a time.
//!
//! The Mac's menu items are Larger Text, Smaller Text and Actual Size.

use std::cell::Cell;

use rune::prefs::Prefs;
use rune::{TextStyle, Tx};
use rune_kit::{Kit, Type};

use super::State;

/// The steps, in percent of the device's own text size.
pub(crate) const STEPS: [u32; 7] = [85, 100, 115, 130, 150, 175, 200];
/// Where the step is kept in the app's settings.
const KEY: &str = "text-size";

/// The step a device draws at until one is chosen: 115% on the Mac, 100% on iPhone.
pub(crate) fn first(phone: bool) -> u32 {
    if phone { 100 } else { 115 }
}

/// The step kept in `prefs`, or the device's `first`.
pub(crate) fn kept(prefs: &Prefs, first: u32) -> u32 {
    crate::prefs::get::<u32>(prefs, KEY)
        .filter(|s| STEPS.contains(s))
        .unwrap_or(first)
}

thread_local! {
    /// The text scale of the device's default size at its first step: above it [`super::Fit`]
    /// stops cutting a label and wraps it. Set as each frame is drawn.
    static PLAIN: Cell<f32> = const { Cell::new(1.0) };
}

/// Sets the scale a label stops being cut above: the device's first step at its default size.
pub(super) fn set_plain(scale: f32) {
    PLAIN.with(|p| p.set(scale));
}

/// Whether `k` draws text larger than the device's first step does.
pub(super) fn larger_than_plain(k: &Kit) -> bool {
    k.text_scale() > PLAIN.with(Cell::get) + 1e-3
}

/// The range the kit draws a text scale in (`Kit::with_text_scale` clamps to it).
const KIT_RANGE: (f32, f32) = (0.5, 3.0);

/// The kit at the device's text scale `device` times the app's `step`. The range applies to the
/// device's scale as the person set it, not to its product with the step: past the kit's top the
/// type grows by the rest, so 3.0 at 115% draws at 3.45, three times the size at 1.0 and 115%.
pub(super) fn kit(dark: bool, device: f32, step: u32) -> Kit {
    let device = if device.is_finite() && device > 0.0 {
        device.clamp(KIT_RANGE.0, KIT_RANGE.1)
    } else {
        1.0
    };
    let total = device * step as f32 / 100.0;
    let mut k = super::theme::kit(dark).with_text_scale(total.min(KIT_RANGE.1));
    super::dialog_surface::apply(&mut k);
    let more = total / total.min(KIT_RANGE.1);
    if more > 1.0 {
        k.ty = Type {
            ui: scale_style(k.ty.ui, more),
            ui_medium: scale_style(k.ty.ui_medium, more),
            ui_compact: scale_style(k.ty.ui_compact, more),
            small: scale_style(k.ty.small, more),
            small_medium: scale_style(k.ty.small_medium, more),
            body: scale_style(k.ty.body, more),
            body_medium: scale_style(k.ty.body_medium, more),
            text_small: scale_style(k.ty.text_small, more),
            text_small_medium: scale_style(k.ty.text_small_medium, more),
            text_xsmall: scale_style(k.ty.text_xsmall, more),
            text_xsmall_medium: scale_style(k.ty.text_xsmall_medium, more),
            mono: scale_style(k.ty.mono, more),
        };
    }
    k
}

/// How many times the theme's own size `k` draws text, past the kit's top too, where
/// `Kit::text_scale` stops.
pub(super) fn grown(k: &Kit) -> f32 {
    k.ty.ui.size / super::theme::kit(false).ty.ui.size
}

/// `t`, one of `k`'s styles, held to the kit's top scale: for chrome that would otherwise take
/// the screen at the app's steps on top of the system's largest size.
pub(super) fn held(t: TextStyle, k: &Kit) -> TextStyle {
    scale_style(t, (KIT_RANGE.1 / grown(k)).min(1.0))
}

/// `t` with its size, line height and tracking multiplied by `by`.
fn scale_style(t: TextStyle, by: f32) -> TextStyle {
    TextStyle {
        size: t.size * by,
        line_height: t.line_height * by,
        tracking: t.tracking * by,
        ..t
    }
}

/// Draws at `to` and keeps it, unless it is already the step.
fn set(st: &mut State, to: u32) {
    if st.text_size != to {
        st.text_size = to;
        st.put(KEY, &to);
    }
}

/// The step `by` places from `now`, if there is one.
fn moved(now: u32, by: isize) -> Option<u32> {
    let at = STEPS.iter().position(|s| *s == now)? as isize + by;
    usize::try_from(at)
        .ok()
        .and_then(|at| STEPS.get(at))
        .copied()
}

/// Whether there is a step above `now`, and one below it: the Mac's Larger text and Smaller text.
pub(crate) fn room(now: u32) -> (bool, bool) {
    (moved(now, 1).is_some(), moved(now, -1).is_some())
}

/// Larger text: one step up; nothing at the top.
pub(crate) fn larger(st: &mut State, _: &mut Tx) {
    if let Some(to) = moved(st.text_size, 1) {
        set(st, to);
    }
}

/// Smaller text: one step down; nothing at the bottom.
pub(crate) fn smaller(st: &mut State, _: &mut Tx) {
    if let Some(to) = moved(st.text_size, -1) {
        set(st, to);
    }
}

/// Actual size: the device's first step, which then follows any later change of it.
pub(crate) fn actual(st: &mut State, _: &mut Tx) {
    st.text_size = st.device.text_size;
    st.unset(KEY);
}

/// The size in points of the app's row text at `step`, with the device's own size left out.
pub(crate) fn points(step: u32) -> u32 {
    (super::theme::kit(false).ty.ui.size * step as f32 / 100.0).round() as u32
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::prefs::Prefs;
    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::Fake;
    use crate::profile::Profile;
    use crate::ui::{Screen, mac};
    use crate::ui_tests::{
        KEPT, MAC, PHONE, click, device, element, headless, home_settled, kept, read,
        settings_open, until,
    };

    /// Home on a device that starts at its own first step: 115% on the Mac, 100% on iPhone.
    fn home(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
        let mut device = device(size, Profile::None);
        device.text_size = first(size == PHONE);
        let mut rt = headless(crate::ui::app(Arc::clone(fake) as _, prefs, device), size);
        rt.frame(0.0);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn step(rt: &mut Runtime<State>) -> u32 {
        read(rt, |st| st.text_size)
    }

    fn stored(rt: &mut Runtime<State>) -> Option<u32> {
        read(rt, |st| st.prefs.get::<u32>(KEY))
    }

    #[test]
    fn minus_and_plus_on_the_settings_row_change_the_kept_step_and_the_number_resets_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, kept(KEPT), PHONE);
        settings_open(&mut rt);
        let name = |rt: &Runtime<State>| element(rt, "text-size-value").unwrap().accessible_name;
        let press = |rt: &mut Runtime<State>, key: &str| {
            click(rt, key);
            rt.frame(1.0 / 60.0);
            assert!(
                read(rt, |st| matches!(st.top(), Screen::Settings(_))),
                "{key} opens nothing"
            );
        };
        assert_eq!(name(&rt).as_deref(), Some("Text size, 13 points"));
        press(&mut rt, "text-size-larger");
        assert_eq!((step(&mut rt), stored(&mut rt)), (115, Some(115)));
        assert_eq!(name(&rt).as_deref(), Some("Text size, 15 points"));
        press(&mut rt, "text-size-smaller");
        press(&mut rt, "text-size-smaller");
        assert_eq!((step(&mut rt), stored(&mut rt)), (85, Some(85)));
        assert_eq!(name(&rt).as_deref(), Some("Text size, 11 points"));
        let off = |rt: &Runtime<State>, key: &str| element(rt, key).unwrap().disabled;
        assert!(off(&rt, "text-size-smaller") && !off(&rt, "text-size-larger"));
        for _ in 0..6 {
            press(&mut rt, "text-size-larger");
        }
        assert_eq!(step(&mut rt), 200);
        assert_eq!(name(&rt).as_deref(), Some("Text size, 26 points"));
        assert!(off(&rt, "text-size-larger") && !off(&rt, "text-size-smaller"));
        press(&mut rt, "text-size-value");
        assert_eq!((step(&mut rt), stored(&mut rt)), (100, None));
        // Both buttons are named, and the keyboard reaches and presses them.
        for (key, words, to) in [
            ("text-size-smaller", "Smaller text", 85),
            ("text-size-larger", "Larger text", 100),
        ] {
            assert_eq!(
                element(&rt, key).unwrap().accessible_name.as_deref(),
                Some(words)
            );
            let on = |rt: &Runtime<State>| {
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(key))
            };
            for _ in 0..80 {
                if on(&rt) {
                    break;
                }
                crate::ui_tests::press(&mut rt, Key::Tab);
            }
            assert!(on(&rt), "Tab does not reach {key}");
            crate::ui_tests::press(&mut rt, Key::Text(" ".into()));
            assert_eq!(step(&mut rt), to, "Space on {key}");
        }
        // Kept on the device: nothing is sent to `yardd`.
        assert!(fake.written().is_empty(), "{:?}", fake.written());
    }

    #[test]
    fn the_device_size_is_held_to_the_kits_range_and_the_step_multiplies_it_past_the_top() {
        let body = |device: f32, step: u32| kit(false, device, step).ty.body.size;
        // At the Mac's 115%, 3.0 draws three times the size 1.0 does: 3.45, not the 3.0 cap.
        assert!((body(3.0, 115) / body(1.0, 115) - 3.0).abs() < 1e-4);
        assert!((body(3.0, 115) / body(3.0, 100) - 1.15).abs() < 1e-4);
        // Under the top the kit's own scaling is used as it is.
        assert_eq!(
            body(1.5, 115),
            Kit::neutral(false).with_text_scale(1.725).ty.body.size
        );
        // A device size past 3.0 is held to it before the step multiplies it; nonsense is 1.0.
        assert_eq!(body(5.0, 115), body(3.0, 115));
        assert_eq!(body(f32::NAN, 115), body(1.0, 115));
        // The line height and the tracking follow the size.
        let (a, b) = (kit(false, 3.0, 115).ty.body, kit(false, 1.0, 115).ty.body);
        assert!((a.line_height / b.line_height - 3.0).abs() < 1e-4);
    }

    #[test]
    fn larger_and_smaller_stop_at_the_end_steps_and_actual_size_goes_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, kept(KEPT), MAC);
        let on = |rt: &mut Runtime<State>| {
            read(rt, |st| (mac::enabled(st).larger, mac::enabled(st).smaller))
        };
        assert_eq!(on(&mut rt), (true, true));
        for _ in 0..10 {
            rt.update(larger);
        }
        assert_eq!(step(&mut rt), 200);
        assert_eq!(on(&mut rt), (false, true));
        for _ in 0..10 {
            rt.update(smaller);
        }
        assert_eq!(step(&mut rt), 85);
        assert_eq!(on(&mut rt), (true, false));
        assert_eq!(stored(&mut rt), Some(85));
        rt.update(actual);
        assert_eq!(step(&mut rt), 115);
        assert_eq!(stored(&mut rt), None);
        assert!(fake.written().is_empty());
    }

    #[test]
    fn the_step_is_there_when_the_app_opens_again() {
        let dir = std::env::temp_dir().join(format!("yard-app-text-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = Prefs::at(file.clone());
        prefs.set("origin", KEPT).unwrap();
        let fake = Arc::new(Fake::console());
        let mut first = home(&fake, prefs, MAC);
        first.update(larger);
        assert_eq!(step(&mut first), 130);
        drop(first);
        // Another run, on the file the first one wrote.
        let mut second = home(&fake, Prefs::at(file), MAC);
        assert_eq!(step(&mut second), 130);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_step_not_among_the_seven_is_not_kept() {
        let mut prefs = Prefs::memory();
        prefs.set(KEY, &120u32).unwrap();
        assert_eq!(super::kept(&prefs, 115), 115);
        assert_eq!(super::kept(&prefs, 100), 100);
        assert_eq!(room(85), (true, false));
        assert_eq!(room(200), (false, true));
    }

    /// D-943-1: the step saved by the old pin is the step read after the move.
    #[test]
    fn old_step_reads() {
        let prefs = crate::prefs::tests::old_prefs("text-size");
        assert_eq!(super::kept(&prefs, 100), 130);
    }
}
