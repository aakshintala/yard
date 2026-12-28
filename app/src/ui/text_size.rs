//! The app's own text size (app.md, Text size): seven steps that multiply the device's size, 115%
//! on the Mac and 100% on iPhone at first. The step is kept in the device's settings, never sent
//! to `yardd`. Settings' "Text size" opens this screen; the Mac's menu moves it a step at a time.
//!
//! The Mac's menu items are Larger Text, Smaller Text and Actual Size.

use std::cell::Cell;

use rune::prefs::Prefs;
use rune::{El, ScrollSpec, TextStyle, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Type};

use super::settings::{head, heading};
use super::{Device, Screen, State};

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
    usize::try_from(at).ok().and_then(|at| STEPS.get(at)).copied()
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

/// The steps screen. `pointed` is the step under the pointer, whose size the sample shows.
#[derive(Default)]
pub(crate) struct TextSize {
    pub(crate) pointed: Option<u32>,
}

/// Opens the steps screen over Settings.
pub(crate) fn open(st: &mut State) {
    super::push(st, Screen::TextSize(TextSize::default()));
}

/// Moves the pointer onto or off a step's row.
fn point(st: &mut State, step: u32, on: bool) {
    if let Screen::TextSize(s) = st.top_mut() {
        if on {
            s.pointed = Some(step);
        } else if s.pointed == Some(step) {
            s.pointed = None;
        }
    }
}

/// A step as Settings and this screen show it: "115%".
pub(crate) fn percent(step: u32) -> String {
    format!("{step}%")
}

fn step_row(step: u32, now: u32, k: &Kit) -> El {
    let on = step == now;
    row()
        .key(format!("text-size-{step}"))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .role("button")
        .label(percent(step))
        .a11y_selected(on)
        .child(
            text(percent(step))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            if on {
                super::icons::mark(&super::icons::CHECK, k.ty.ui.size, k.c.text_base)
            } else {
                rune::el().w(k.ty.ui.size).h(k.ty.ui.size)
            },
        )
        .on_press(move |st: &mut State| set(st, step))
        .on_hover_change(move |st: &mut State, on, _: &mut Tx| point(st, step, on))
}

pub(crate) fn view(s: &TextSize, k: &Kit, back: bool, device: &Device) -> El {
    let now = device.text_size;
    let shown = s.pointed.unwrap_or(now);
    // `k` draws at `now` times the device's size; the sample at `shown` is that type by the ratio.
    let body = scale_style(k.ty.body, shown as f32 / now as f32);
    let mut steps = col().key("text-size-steps").w_full();
    for step in STEPS {
        steps = steps.child(step_row(step, now, k));
    }
    let sample = text("Yard keeps the threads, tickets and roles of the factory.")
        .key("text-size-sample")
        .font(body)
        .color(k.c.text_base)
        .wrap()
        .px(16.0)
        .py(12.0);
    let reset = row().w_full().px(16.0).py(8.0).child(
        Button::new("Actual size")
            .variant(ButtonVariant::Outline)
            .on_press(actual)
            .build(k)
            .key("text-size-actual"),
    );
    col()
        .key("text-size")
        .w_full()
        .h_full()
        .child(head("Text size", back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(heading(&format!("Sample at {}", percent(shown)), k))
                .child(sample)
                .child(heading("Steps", k))
                .child(steps)
                .child(reset),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use rune::prefs::Prefs;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::{mac, settings};
    use crate::profile::Profile;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, compare, device, has, headless, home_settled, kept, read, rect,
        settings_open, texts, until,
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

    /// The steps screen over Settings, as the Mac's Settings menu item opens it.
    fn steps_on_the_mac(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, kept(KEPT), MAC);
        rt.update(settings::open_from_menu);
        until(&mut rt, |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()));
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        rt
    }

    fn step(rt: &mut Runtime<State>) -> u32 {
        read(rt, |st| st.text_size)
    }

    fn stored(rt: &mut Runtime<State>) -> Option<u32> {
        read(rt, |st| st.prefs.get::<u32>(KEY))
    }

    fn shows(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    #[test]
    fn the_settings_row_opens_seven_steps_and_a_pressed_step_is_drawn_and_kept() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, kept(KEPT), PHONE);
        settings_open(&mut rt);
        assert!(shows(&rt, "100%"), "{:?}", texts(&rt));
        crate::ui_tests::tap(&mut rt, "settings-text-size");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "text-size"));
        for s in STEPS {
            assert!(has(&rt, &format!("text-size-{s}")), "no {s}%");
        }
        // The tap leaves the pointer over a step, which the sample would show.
        rt.pointer_move(1.0, 1.0);
        rt.frame(1.0 / 60.0);
        compare(&mut rt, "text-size-phone");
        let before = rect(&rt, "text-size-sample")[3];
        crate::ui_tests::tap(&mut rt, "text-size-150");
        rt.frame(1.0 / 60.0);
        assert_eq!(step(&mut rt), 150);
        assert_eq!(stored(&mut rt), Some(150));
        assert!(shows(&rt, "Sample at 150%"));
        // The whole app draws larger, the sample with it.
        assert!(rect(&rt, "text-size-sample")[3] > before);
        rt.update(|st, _| crate::ui::back(st));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert!(shows(&rt, "150%"), "{:?}", texts(&rt));
        // Kept on the device: nothing is sent to `yardd`.
        assert!(fake.written().is_empty(), "{:?}", fake.written());
    }

    #[test]
    fn on_the_mac_the_steps_start_at_115_and_the_sample_follows_the_pointer() {
        let fake = Arc::new(Fake::console());
        let mut rt = steps_on_the_mac(&fake);
        assert_eq!(step(&mut rt), 115);
        compare(&mut rt, "text-size-mac");
        assert!(shows(&rt, "Sample at 115%"));
        let before = rect(&rt, "text-size-sample")[3];
        let [x, y, w, h] = rect(&rt, "text-size-200");
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert!(shows(&rt, "Sample at 200%"), "{:?}", texts(&rt));
        assert!(rect(&rt, "text-size-sample")[3] > before);
        // Pointing changes nothing kept.
        assert_eq!(step(&mut rt), 115);
        rt.pointer_move(1.0, 1.0);
        rt.frame(1.0 / 60.0);
        assert!(shows(&rt, "Sample at 115%"));
    }

    /// The height of the sample on the steps screen with the device at `system` and the app at
    /// `step`, with `pointed` pointed at when it is given. Pointed by the state, not the pointer:
    /// the rows move as the sample shrinks.
    fn sample(system: f32, step: u32, pointed: Option<u32>) -> f32 {
        let fake = Arc::new(Fake::console());
        let mut rt = steps_on_the_mac(&fake);
        rt.set_system_text_scale(system);
        while self::step(&mut rt) != step {
            rt.update(if step > 115 { larger } else { smaller });
        }
        if let Some(to) = pointed {
            rt.update(move |st, _| point(st, to, true));
        }
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        if let Some(to) = pointed {
            assert!(shows(&rt, &format!("Sample at {to}%")), "{:?}", texts(&rt));
        }
        rect(&rt, "text-size-sample")[3]
    }

    #[test]
    fn the_sample_is_the_pointed_step_times_the_devices_size_even_past_the_kits_top() {
        // The device at 200% and the app at 200%: the product is 4, past the kit's top of 3.
        // Pointing at 100% draws the sample as the app does once 100% is kept: at 2.0.
        assert_eq!(sample(2.0, 200, Some(100)), sample(2.0, 100, None));
        // The device at 300% and the app at 200%: pointing at 85% is 2.55.
        assert_eq!(sample(3.0, 200, Some(85)), sample(3.0, 85, None));
        assert!(sample(3.0, 200, Some(85)) < sample(3.0, 200, None));
    }

    #[test]
    fn the_device_size_is_held_to_the_kits_range_and_the_step_multiplies_it_past_the_top() {
        let body = |device: f32, step: u32| kit(false, device, step).ty.body.size;
        // At the Mac's 115%, 3.0 draws three times the size 1.0 does: 3.45, not the 3.0 cap.
        assert!((body(3.0, 115) / body(1.0, 115) - 3.0).abs() < 1e-4);
        assert!((body(3.0, 115) / body(3.0, 100) - 1.15).abs() < 1e-4);
        // Under the top the kit's own scaling is used as it is.
        assert_eq!(body(1.5, 115), Kit::neutral(false).with_text_scale(1.725).ty.body.size);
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
        let on = |rt: &mut Runtime<State>| read(rt, |st| (mac::enabled(st).larger, mac::enabled(st).smaller));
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
