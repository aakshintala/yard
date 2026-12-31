//! Home title pill and search capsule.

use super::*;
use crate::ui;

/// How far the list scrolls before the large "Yard" is under the top, in points.
pub(super) const TITLE_GONE: f32 = 46.0;

/// The pill on the left once "Yard" has scrolled under the top: Yard's mark and "Yard". It does
/// nothing when tapped (console-api.md, "The phone, under 900px", Home).
pub(super) fn yard_pill(k: &Kit) -> El {
    let pill = row()
        .key("home-pill")
        .gap(6.0)
        .px(10.0)
        .py(6.0)
        .center_y()
        .radius(18.0)
        .child(mark::view(None, None, "yardd", 20.0, false, k).a11y_hidden())
        .child(text("Yard").font(k.ty.ui).color(k.c.text_base));
    ui::bar::panel(pill, k).pin(Some(16.0), Some(8.0), None, None)
}

/// The search capsule under "Yard" and its health line in the left column (console-api.md,
/// Amendment 2026-12-09 (23)): "Search" and the shortcut, in the shape of the other floating
/// controls.
pub(super) fn search_capsule(k: &Kit) -> El {
    row().w_full().px(16.0).pb(8.0).child(
        row()
            .key("side-search")
            .w_full()
            .h(32.0)
            .px(12.0)
            .gap(10.0)
            .radius(16.0)
            .fill(k.c.bg_deep)
            .center_y()
            .role("button")
            .label("Search")
            .on_press(ui::search::open)
            .child(text("Search").font(k.ty.ui).color(k.c.text_muted).grow(1.0))
            .child(
                text("⌘K")
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .a11y_hidden(),
            ),
    )
}
