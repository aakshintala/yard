//! The shared raised surface for every app dialog (app.md, Dialog surfaces).

use rune_kit::{DialogMetrics, Kit};

/// Keep Rune's dialog layout and overlay shadow, changing only its surface and edge.
pub(super) fn apply(k: &mut Kit) {
    k.metrics.dialog = Some(DialogMetrics {
        fill: Some(k.c.surface_raised),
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
            assert_eq!(metrics.fill, Some(k.c.surface_raised));
            assert_eq!(metrics.border_width, 1.0);
            assert_eq!(metrics.border_color, Some(k.c.border_base));
            assert_ne!(k.c.surface_raised, k.c.page);
            if dark {
                assert!(k.c.surface_raised.r > k.c.page.r);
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
            assert_eq!(panel.fill, k.c.surface_raised);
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
