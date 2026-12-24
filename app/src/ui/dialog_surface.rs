//! The shared raised surface for every app dialog (app.md, Dialog surfaces).

use rune::{Cx, El};
use rune_kit::{DialogMetrics, Kit};

use super::State;

/// Rune's own layer margin around a dialog, for one that sets none.
pub(super) const MARGIN: f32 = 16.0;

/// Keeps the dialog just built on `layer` clear of the safe area and the keyboard: a dialog
/// centres in the whole window, and a tall one would reach under the status bar. `margin` is the
/// dialog's own layer margin, kept inside them.
pub(super) fn keep_clear(cx: &Cx<State>, margin: f32, layer: &mut Vec<El>) {
    let [top, right, bottom, left] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    if let Some(boxed) = layer.pop() {
        layer.push(
            boxed
                .pt(margin + top)
                .pr(margin + right)
                .pb(margin + bottom)
                .pl(margin + left),
        );
    }
}

/// Keep Rune's dialog layout and overlay shadow, changing only its surface and edge.
pub(super) fn apply(k: &mut Kit) {
    // The app paints bg_base behind dialogs; neutral's surface_raised is the same colour.
    // A small amount of the theme's text colour separates the panel in both modes.
    let fill =
        k.c.bg_base
            .mix(k.c.text_base, if k.dark { 0.10 } else { 0.025 });
    k.metrics.dialog = Some(DialogMetrics {
        fill: Some(fill),
        border_width: 1.0,
        border_color: Some(k.c.border_base),
        ..DialogMetrics::kit(k)
    });
}

#[cfg(test)]
mod tests {
    use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col};
    use rune_kit::Dialog;

    struct State {
        dark: bool,
        open: bool,
    }

    fn view(st: &State, _: &mut Cx<State>) -> El {
        let k = super::super::text_size::kit(st.dark, 1.0, 100);
        let mut layer = Vec::new();
        Dialog::new("surface-test", "A dialog")
            .open(st.open)
            .fit()
            .child(col().w(120.0).h(40.0))
            .on_close(|st: &mut State| st.open = false)
            .build(&k, &mut layer);
        rune_kit::root(col().w_full().h_full(), layer)
    }

    #[test]
    fn dialogs_use_the_raised_surface_and_keep_their_shadow_and_close_behavior() {
        for dark in [false, true] {
            let k = super::super::text_size::kit(dark, 1.0, 100);
            let metrics = k.metrics.dialog.unwrap();
            let fill = metrics.fill.expect("dialog has a surface");
            assert_eq!(metrics.border_width, 1.0);
            assert_eq!(metrics.border_color, Some(k.c.border_base));
            assert_ne!(fill, k.c.bg_base);
            if dark {
                assert!(fill.r > k.c.bg_base.r);
            }
            let mut rt = Runtime::new(
                State { dark, open: true },
                view,
                (400.0, 300.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            let elements = rt.elements();
            let panel = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("surface-test-dialog"))
                .unwrap();
            assert_eq!(panel.fill, fill);
            assert_eq!(panel.border_color, Some(k.c.border_base));
            assert!(!rt.presented_pose(&panel.path).unwrap().shadows().is_empty());
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            rt.frame(0.1);
            assert!(!rt.state.open);
        }
    }
}
