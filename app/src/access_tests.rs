//! Reading aloud and text size (`yard/docs/design/app.md`, Accessibility), checked on every
//! screen a test draws: [`check`] runs from [`compare`](crate::ui_tests::compare), so each kept
//! drawing is also a walk of that screen's accessibility tree and a render at each text size,
//! scrolled from its top to its foot. The binary's own `--text-scale` flag is run in
//! `tests/text_scale.rs`.
//!
//! A Mac screen is also drawn at the app's 115%.

use rune::Runtime;

use crate::access_walk::unnamed;
use crate::ui::{State, text_size};
use crate::ui_tests::read;

/// The device's text sizes the screens are drawn at: the default, iPhone's largest size before
/// the accessibility sizes (XXXL, 23 over 17 points), and the largest the kit draws (Rune's
/// `TEXT_SCALES`), which iPhone's largest accessibility size (AX5, 53 over 17) reaches.
pub(crate) const SIZES: [f32; 3] = [1.0, 23.0 / 17.0, 3.0];

/// Walks `name`'s accessibility tree, then draws it at each of [`SIZES`], scrolled through: panics
/// on a control with no name or no role, and on a control or text the larger text clips. The
/// runtime is left at the default size and where it was scrolled.
pub(crate) fn check(rt: &mut Runtime<State>, name: &str) {
    let unnamed = unnamed(&rt.accessibility_json());
    assert!(
        unnamed.is_empty(),
        "{name}: controls with no name or no role in the accessibility tree:\n{}",
        unnamed.join("\n")
    );
    // A line the screen cuts short with "…" at the default size is meant to be: only a line the
    // larger text cuts is a defect.
    let mut meant_cut = None;
    // The Mac's screens are drawn again at its first step of the app's own text size, 115%.
    let (phone, drawn) = read(rt, |st| (st.device.phone, st.text_size));
    let steps: &[u32] = if phone {
        &[drawn]
    } else {
        &[drawn, text_size::first(false)]
    };
    for &step in steps {
        set_step(rt, step);
        for scale in SIZES {
            rt.set_system_text_scale(scale);
            settle(rt);
            let seen = through(rt, meant_cut.as_deref());
            if meant_cut.is_none() {
                meant_cut = Some(seen.cut);
            }
            let clipped = seen.lines;
            if !clipped.is_empty() {
                set_step(rt, drawn);
                rt.set_system_text_scale(1.0);
                settle(rt);
                panic!(
                    "{name} at text size {scale} and the app's {step}%: clipped:\n{}",
                    clipped.join("\n")
                );
            }
        }
    }
    set_step(rt, drawn);
    rt.set_system_text_scale(1.0);
    settle(rt);
}

/// Draws at the app's own text size `step`, kept nowhere.
fn set_step(rt: &mut Runtime<State>, step: u32) {
    rt.update(move |st, _| st.text_size = step);
}

fn settle<S: 'static>(rt: &mut Runtime<S>) {
    for _ in 0..60 {
        // The walk reads layout and text metrics, not pixels. Keep the full layout, motion and
        // visibility pipeline, without rasterizing strokes and glyphs at every scroll step.
        if !rt.step_headless(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
}

/// What [`clipped`] finds: a line for each fault, and each text cut short with "…".
#[derive(Default)]
struct Seen {
    lines: Vec<String>,
    cut: Vec<String>,
    /// The keys of the controls that were on show at some step.
    shown: Vec<String>,
}

impl Seen {
    fn add(&mut self, more: Seen) {
        for line in more.lines {
            if !self.lines.contains(&line) {
                self.lines.push(line);
            }
        }
        self.cut.extend(more.cut);
        for key in more.shown {
            if !self.shown.contains(&key) {
                self.shown.push(key);
            }
        }
    }
}

/// What [`clipped`] finds with each view that scrolls down taken from its top to its foot in
/// steps of most of its height, and then put back where it was.
fn through<S: 'static>(rt: &mut Runtime<S>, meant_cut: Option<&[String]>) -> Seen {
    let mut found = clipped(rt, meant_cut);
    let views: Vec<(String, [f32; 4])> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && !e.inert && e.scroll_axes[1] && e.visible[3] > 0.0)
        .filter_map(|e| Some((e.key?, e.rect)))
        .collect();
    for (key, [x, y, w, h]) in views {
        let Some((_, end)) = rt.scroll_max_f64(&key) else {
            continue;
        };
        let Some((_, start)) = rt.scroll_offset_f64(&key) else {
            continue;
        };
        if end < 0.5 {
            continue;
        }
        let (at_x, at_y) = (x + w / 2.0, y + h / 2.0);
        let offset = |rt: &Runtime<S>| rt.scroll_offset_f64(&key).map_or(0.0, |o| o.1);
        // A positive delta moves the content down: the view goes toward its top.
        rt.wheel_xy(at_x, at_y, 0.0, start as f32 + 1.0);
        settle(rt);
        let mut last = f64::NAN;
        while offset(rt) > last || last.is_nan() {
            last = offset(rt);
            found.add(clipped(rt, meant_cut));
            rt.wheel_xy(at_x, at_y, 0.0, -(h * 0.8));
            settle(rt);
        }
        rt.wheel_xy(at_x, at_y, 0.0, (offset(rt) - start) as f32);
        settle(rt);
    }
    found
}

/// Each control drawn now whose box runs past the window's sides or is cut by what holds it, and
/// each text that overflows or loses a line in its box.
fn clipped<S: 'static>(rt: &Runtime<S>, meant_cut: Option<&[String]>) -> Seen {
    let els = rt.elements();
    let (width, height) = rt.viewport();
    let live = |i: usize| {
        let e = &els[i];
        !e.exiting && !e.virtual_extent && !e.inert && e.opacity > 0.0 && !e.in_growing_row
    };
    // A control takes focus and is not a view that scrolls.
    let is_control = |i: usize| els[i].focusable && els[i].scroll_axes == [false, false];
    // The control a text is in, if any: the nearest one holding it.
    let control = |mut i: usize| loop {
        if is_control(i) {
            return Some(i);
        }
        i = els[i].parent?;
    };
    // The elements above `i`, nearest first.
    let above = |i: usize| std::iter::successors(els[i].parent, |&p| els[p].parent);
    let name = |i: usize| {
        let e = &els[i];
        let what = e
            .key
            .clone()
            .or_else(|| e.accessible_name.clone())
            .or_else(|| e.text.clone())
            .unwrap_or_else(|| e.path.clone());
        format!("{} {what}", e.role)
    };
    let mut out = Seen::default();
    for (i, e) in els.iter().enumerate() {
        if !live(i) || e.rect[2] <= 0.0 || e.rect[3] <= 0.0 {
            continue;
        }
        let [x, y, w, h] = e.rect;
        // Inside something that scrolls, which may hold more than the window.
        let sideways = above(i).any(|p| els[p].scroll_axes[0]);
        let down = above(i).any(|p| els[p].scroll_axes[1]);
        let [vx, _, vw, vh] = e.visible;
        let c = control(i);
        let held = || c.map_or_else(|| "the screen".to_owned(), name);
        if is_control(i) {
            if vh > 0.0
                && let Some(key) = &e.key
            {
                out.shown.push(key.clone());
            }
            let past = !sideways && (x < -0.5 || x + w > width + 0.5);
            let cut = !sideways && vh > 0.0 && (vx > x + 0.5 || vw < w - 0.5);
            if past || cut {
                out.lines.push(format!(
                    "  {} runs past its sides: x {x:.0} to {:.0}, shown {vx:.0} to {:.0}, window {width:.0}",
                    name(i),
                    x + w,
                    vx + vw
                ));
                continue;
            }
        }
        if !down && y + h > height + 0.5 {
            out.lines.push(format!(
                "  {} runs past the window's foot: y {y:.0} to {:.0}, window {height:.0}",
                name(i),
                y + h
            ));
            continue;
        }
        // Held by a box that clips and does not scroll down, cut at its top or foot. What is in a
        // view that scrolls is cut by it all the time, and is checked where the view is scrolled to.
        if !down
            && let Some(p) = above(i).find(|&p| els[p].clips && !els[p].scroll_axes[1])
            && !els[p].scroll_axes[0]
        {
            let [_, py, _, ph] = els[p].rect;
            if y < py - 0.5 || y + h > py + ph + 0.5 {
                out.lines.push(format!(
                    "  {} is cut by {}: y {y:.0} to {:.0}, held y {py:.0} to {:.0}",
                    name(i),
                    name(p),
                    y + h,
                    py + ph
                ));
                continue;
            }
        }
        // A text field's own line scrolls sideways under its caret.
        if c.is_some_and(|c| els[c].role == "textbox") {
            continue;
        }
        if let Some([tw, th]) = e.text_size {
            let room = [w - e.inset[0] - e.inset[2], h - e.inset[1] - e.inset[3]];
            if e.text_cut && c.is_some() {
                let words = e.text.clone().unwrap_or_default();
                if meant_cut.is_some_and(|m| !m.contains(&words)) {
                    out.lines
                        .push(format!("  text {words:?} in {} is cut short", held()));
                }
                out.cut.push(words);
            } else if !e.wrap && !e.truncate && tw > room[0] + 0.5 {
                out.lines.push(format!(
                    "  text {:?} in {} is cut at the side",
                    e.text,
                    held()
                ));
            } else if th > room[1] + 0.5 {
                out.lines
                    .push(format!("  text {:?} in {} loses a line", e.text, held()));
            }
        }
    }
    out
}

#[test]
fn an_unnamed_control_fails_the_walk() {
    let tree = rune::rune_json::json!({
        "role": "window",
        "children": [
            {"role": "button", "key": "send", "name": "Send"},
            {"role": "button", "key": "blank"},
            {"role": "generic-container", "key": "row", "name": "Row", "actions": ["click"]},
            {"role": "text-input", "key": "field", "name": " "},
            {"role": "check-box", "key": "tick"},
            {"role": "label", "name": "Just words"},
        ]
    });
    assert_eq!(
        unnamed(&tree),
        [
            "  button blank: no name",
            "  generic-container row: no role",
            "  text-input field: no name",
            "  check-box tick: no name",
        ]
    );
}

/// A text field with no label, and a press with no words, as Rune draws them: the walk names
/// both, and passes the same field once it has a label.
#[test]
fn a_drawn_unnamed_field_fails_the_walk() {
    use rune::{App, AppSpec, Env, TextEdit, col, text};
    use rune_kit::{Kit, TextInput};
    type Probe = (TextEdit, Option<&'static str>);
    let spec = AppSpec::new(
        "Probe",
        (300.0, 300.0),
        || (TextEdit::new(String::new()), None),
        |(edit, label): &Probe, _| {
            let k = Kit::neutral(false);
            let mut field = TextInput::new(edit).width(None);
            if let Some(label) = label {
                field = field.label(*label);
            }
            let body = col()
                .child(
                    field
                        .on_edit(|p: &mut Probe| &mut p.0)
                        .build(&k)
                        .key("field"),
                )
                .child(
                    col()
                        .key("press")
                        .on_press(|_: &mut Probe| {})
                        .child(text("Open")),
                )
                .child(col().key("blank").on_press(|_: &mut Probe| {}));
            rune_kit::root(body, Vec::new())
        },
    );
    rune::text::set_system_fonts(false);
    let mut rt = App::new(spec).headless_runtime((300.0, 300.0), Env::new(false, 2.0));
    rt.frame(0.0);
    let drawn = unnamed(&rt.accessibility_json());
    rt.update(|st, _| st.1 = Some("Name"));
    rt.frame(1.0 / 60.0);
    let labelled = unnamed(&rt.accessibility_json());
    assert_eq!(
        drawn,
        ["  text-input input: no name", "  button blank: no name"]
    );
    assert_eq!(labelled, ["  button blank: no name"]);
}

#[test]
fn text_follows_the_devices_text_size() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    let height = |rt: &Runtime<State>| {
        let roles = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Direct"));
        roles
            .and_then(|e| e.text_size)
            .expect("Home draws the Direct heading")[1]
    };
    let mut heights = Vec::new();
    for scale in SIZES {
        rt.set_system_text_scale(scale);
        settle(&mut rt);
        heights.push(height(&rt));
    }
    for (scale, h) in SIZES.iter().zip(&heights) {
        let grown = h / heights[0];
        assert!(
            (grown - scale).abs() < 0.1,
            "at {scale} the heading is {grown}× as tall: {heights:?}"
        );
    }
}

#[test]
fn the_walk_scrolls_to_controls_below_the_fold() {
    use rune::{App, AppSpec, Env, ScrollSpec, col, el};
    use rune_kit::{Button, Kit};
    let spec = AppSpec::new(
        "Probe",
        (300.0, 300.0),
        || (),
        |_: &(), _| {
            let k = Kit::neutral(false);
            let tall = col()
                .child(el().h(900.0))
                .child(
                    Button::new("Far down")
                        .on_press(|_: &mut ()| {})
                        .build(&k)
                        .key("far"),
                )
                .child(el().h(100.0));
            let view = col()
                .key("view")
                .w_full()
                .h(300.0)
                .scroll(ScrollSpec::default())
                .child(tall);
            rune_kit::root(view, Vec::new())
        },
    );
    rune::text::set_system_fonts(false);
    let mut rt = App::new(spec).headless_runtime((300.0, 300.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(!clipped(&rt, None).shown.contains(&"far".to_owned()));
    let walked = through(&mut rt, None);
    assert!(
        walked.shown.contains(&"far".to_owned()),
        "{:?}",
        walked.shown
    );
    // The view is put back where it was.
    assert_eq!(rt.scroll_offset_f64("view").map(|o| o.1), Some(0.0));
}
