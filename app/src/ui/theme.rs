//! Light or dark (app.md, Theme): "System", which follows the device, "Light" or "Dark", chosen on
//! Settings' "Theme" row. The choice is kept in the device's settings, never sent to `yardd`. The
//! app draws its own screens in it; this also tells what the system draws for the app.

use rune::prefs::Prefs;
use rune::{ColorScheme, El, StatusBarStyle, SystemChrome, Tx, text};
use rune_kit::{Kit, RadioGroup, RadioItem, SegmentedControl, SegmentedMetrics};

use super::State;

/// Where the choice is kept in the app's settings.
const KEY: &str = "theme";

/// The choices as the row shows them, each with the word it is kept as.
const CHOICES: [(ColorScheme, &str, &str); 3] = [
    (ColorScheme::System, "system", "System"),
    (ColorScheme::Light, "light", "Light"),
    (ColorScheme::Dark, "dark", "Dark"),
];

/// The choice kept in `prefs`; "System" when none is kept or what is kept does not read.
pub fn kept(prefs: &Prefs) -> ColorScheme {
    crate::prefs::get::<String>(prefs, KEY)
        .and_then(|kept| CHOICES.iter().find(|(_, word, _)| *word == kept))
        .map_or(ColorScheme::System, |(theme, ..)| *theme)
}

/// Whether the app draws dark: what `theme` says, or else what the device does.
pub(super) fn dark(theme: ColorScheme, system_dark: bool) -> bool {
    match theme {
        ColorScheme::System => system_dark,
        ColorScheme::Light => false,
        ColorScheme::Dark => true,
    }
}

/// The iPhone's status bar under `theme`: light marks over a dark app, dark over a light one.
pub(super) fn chrome(theme: ColorScheme) -> SystemChrome {
    SystemChrome::new().status_bar_style(match theme {
        ColorScheme::System => StatusBarStyle::Auto,
        ColorScheme::Light => StatusBarStyle::Dark,
        ColorScheme::Dark => StatusBarStyle::Light,
    })
}

/// Draws in `to` from the next frame, keeps it, and tells the system: the window's title bar, the
/// Mac's menus and the iPhone's status bar.
fn set(st: &mut State, to: ColorScheme, tx: &mut Tx) {
    if let Some((_, word, _)) = CHOICES.iter().find(|(theme, ..)| *theme == to) {
        st.put(KEY, word);
    }
    st.theme = to;
    // Both, as the Mac's window holds the choice it opened with over the app's.
    tx.set_color_scheme(to);
    if let Some(handle) = &st.handle {
        handle.set_color_scheme(to);
    }
    tx.set_system_chrome(chrome(to));
}

/// The space left and right of the row's content.
const INSET: f32 = 16.0;

/// Settings' "Theme" row in a pane `width` points wide: the label, and the three choices beside it,
/// or under it when the text is too large for both.
pub(super) fn row(theme: ColorScheme, k: &Kit, width: f32) -> El {
    rune::row()
        .key("settings-theme")
        .w_full()
        .flex_wrap()
        .px(INSET)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Theme")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .wrap(),
        )
        .child(choices(theme, k, width - 2.0 * INSET))
}

/// The three choices in `room` points: one control in a line, or one over the other when a word
/// would be cut in a third of the line.
fn choices(theme: ColorScheme, k: &Kit, room: f32) -> El {
    let padding = SegmentedMetrics::kit(k).padding_x;
    let widest = CHOICES
        .iter()
        .map(|(_, _, label)| rune::text::measure(label, &[], k.ty.ui, None).0)
        .fold(0.0, f32::max);
    if (widest + 2.0 * padding) * CHOICES.len() as f32 > room {
        let mut group = RadioGroup::new().label("Theme").hide_label();
        for (to, word, label) in CHOICES {
            group = group.item(
                RadioItem::new(label, to == theme)
                    .key(format!("theme-{word}"))
                    .on_select_tx(move |st: &mut State, tx| set(st, to, tx)),
            );
        }
        return group.build(k).key("theme-choice").w_full();
    }
    let selected = CHOICES.iter().position(|(choice, ..)| *choice == theme);
    let mut control = SegmentedControl::new(&CHOICES.map(|(_, _, label)| label), selected)
        .label("Theme")
        .fit();
    for (i, (_, word, _)) in CHOICES.iter().enumerate() {
        control = control.segment_key(i, format!("theme-{word}"));
    }
    control
        .on_pick(|st: &mut State, i, tx| {
            if let Some((to, ..)) = CHOICES.get(i) {
                set(st, *to, tx);
            }
        })
        .build(k)
        .key("theme-choice")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::settings::tests::reach;
    use crate::ui_tests::{
        KEPT, PHONE, click, device_for, element, headless, home_settled, kept, on_screen, press,
        rect, runtime, settings_open, texts, until,
    };

    /// Settings on the iPhone, read, its "Theme" row on screen.
    fn settings(prefs: Prefs) -> Runtime<State> {
        let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        settings_open(&mut rt);
        reach(&mut rt, "theme-choice");
        rt
    }

    /// Whether the screen is drawn dark, by the ink of the row's label.
    #[track_caller]
    fn drawn_dark(rt: &mut Runtime<State>) -> bool {
        // Rune eases a colour into its new value.
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let ink = on_screen(rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Theme"))
            .unwrap_or_else(|| panic!("no Theme in {:?}", texts(rt)))
            .text_color
            .expect("text has an ink");
        match ink {
            ink if ink == Kit::neutral(true).c.text_base => true,
            ink if ink == Kit::neutral(false).c.text_base => false,
            ink => panic!(
                "neither theme's ink: {ink:?}, {:?} {:?}",
                Kit::neutral(true).c.text_base,
                Kit::neutral(false).c.text_base
            ),
        }
    }

    /// The choices VoiceOver reads as chosen.
    fn chosen(rt: &Runtime<State>) -> Vec<String> {
        on_screen(rt)
            .into_iter()
            .filter(|e| e.role == "radio" && e.item_selected)
            .filter_map(|e| e.label)
            .collect()
    }

    #[test]
    fn each_choice_draws_over_a_light_and_a_dark_device_and_follows_its_changes() {
        let mut rt = settings(kept(KEPT));
        assert_eq!(chosen(&rt), ["System"], "until one is made");
        for (key, label, over_light, over_dark, bar) in [
            ("theme-light", "Light", false, false, StatusBarStyle::Dark),
            ("theme-dark", "Dark", true, true, StatusBarStyle::Light),
            ("theme-system", "System", false, true, StatusBarStyle::Auto),
        ] {
            click(&mut rt, key);
            assert_eq!(chosen(&rt), [label]);
            assert_eq!(rt.system_chrome().status_bar_style, bar, "{label}");
            // The device changes while the app is open.
            for (device, want) in [(false, over_light), (true, over_dark), (false, over_light)] {
                rt.set_system_dark(device);
                assert_eq!(drawn_dark(&mut rt), want, "{label} over dark={device}");
            }
        }
    }

    #[test]
    fn the_choice_is_kept_over_a_restart_and_the_app_opens_in_it() {
        let dir = std::env::temp_dir().join(format!("yard-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let prefs = || {
            let mut prefs = Prefs::at(&file);
            prefs.set("origin", KEPT).unwrap();
            prefs
        };
        for (key, theme, dark) in [
            ("theme-dark", ColorScheme::Dark, true),
            ("theme-light", ColorScheme::Light, false),
        ] {
            click(&mut settings(prefs()), key);
            assert_eq!(super::kept(&prefs()), theme);
            opens_in(prefs(), dark);
            assert_eq!(
                settings_dark(prefs(), !dark),
                dark,
                "{theme:?} after a restart"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first frame of a fresh start, on a device the other way round, is drawn `dark` or
    /// not. Rune's headless runtime does not take the status bar an app launches with.
    #[track_caller]
    fn opens_in(prefs: Prefs, dark: bool) {
        let fake = Arc::new(Fake::console());
        let app = crate::ui::app(fake as _, prefs, device_for(PHONE));
        let mut rt = headless(app, PHONE);
        rt.set_system_dark(!dark);
        rt.frame(0.0);
        let inks: Vec<_> = on_screen(&rt)
            .into_iter()
            .filter_map(|e| e.text_color)
            .collect();
        let [chosen, other] = [dark, !dark].map(|dark| Kit::neutral(dark).c.text_base);
        assert!(
            inks.contains(&chosen) && !inks.contains(&other),
            "dark={dark} on the first frame: {inks:?}"
        );
    }

    /// Settings of a fresh start on a device that is dark or not, as drawn.
    fn settings_dark(prefs: Prefs, device: bool) -> bool {
        let mut rt = settings(prefs);
        rt.set_system_dark(device);
        drawn_dark(&mut rt)
    }

    #[test]
    fn a_stored_value_that_does_not_read_is_system() {
        let mut prefs = kept(KEPT);
        prefs.set("theme", &2i64).unwrap();
        assert_eq!(super::kept(&prefs), ColorScheme::System, "not a word");
        prefs.set("theme", "Dark").unwrap();
        assert_eq!(super::kept(&prefs), ColorScheme::System, "not as written");
        let mut prefs = kept(KEPT);
        prefs.set("theme", "sepia").unwrap();
        let mut rt = settings(prefs);
        assert_eq!(chosen(&rt), ["System"]);
        for device in [false, true] {
            rt.set_system_dark(device);
            assert_eq!(drawn_dark(&mut rt), device);
        }
    }

    #[test]
    fn the_control_is_named_and_the_keyboard_chooses_in_it() {
        let mut rt = settings(kept(KEPT));
        let control = element(&rt, "theme-choice").expect("the control");
        assert_eq!(
            (control.role, control.label.as_deref()),
            ("radiogroup", Some("Theme"))
        );
        let names: Vec<_> = on_screen(&rt)
            .into_iter()
            .filter(|e| e.role == "radio")
            .filter_map(|e| e.label)
            .collect();
        assert_eq!(names, ["System", "Light", "Dark"]);
        // Tab reaches the chosen one; the arrows move the choice.
        let focused = |rt: &Runtime<State>| {
            on_screen(rt)
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };
        for _ in 0..80 {
            if focused(&rt).as_deref() == Some("theme-system") {
                break;
            }
            press(&mut rt, Key::Tab);
        }
        assert_eq!(focused(&rt).as_deref(), Some("theme-system"));
        press(&mut rt, Key::Right);
        assert_eq!(chosen(&rt), ["Light"]);
        press(&mut rt, Key::Right);
        assert_eq!(chosen(&rt), ["Dark"]);
    }

    #[test]
    fn with_large_text_the_control_is_under_its_label_and_whole() {
        let mut rt = settings(kept(KEPT));
        for scale in [1.0, 2.0, 3.0] {
            rt.set_system_text_scale(scale);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            reach(&mut rt, "theme-choice");
            let row = rect(&rt, "settings-theme");
            let control = rect(&rt, "theme-choice");
            assert!(
                control[0] >= row[0] && control[0] + control[2] <= row[0] + row[2],
                "{scale}: {control:?} in {row:?}"
            );
            for key in ["theme-system", "theme-light", "theme-dark"] {
                let e = element(&rt, key).unwrap();
                assert_eq!(e.visible[2], e.rect[2], "{scale}: {key} is cut: {e:?}");
            }
            let label = on_screen(&rt)
                .into_iter()
                .find(|e| e.text.as_deref() == Some("Theme"))
                .unwrap()
                .rect;
            if scale > 2.5 {
                assert!(
                    control[1] >= label[1] + label[3],
                    "{scale}: {control:?} {label:?}"
                );
            }
        }
    }
}
