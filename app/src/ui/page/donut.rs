//! Donut charts for page shares, drawn with theme colours and a text legend.

use rune::shape::Shape;
use rune::{El, col, el, row};
use rune_kit::Kit;

use super::bars::dimmed;
use super::{figure_with_money, plain, weak, wrapped};
use crate::client::page::{Bar, Format};
use crate::profile::Zone;

/// `held` is the slice its column is held to; the others are dimmed.
pub(super) fn draw(
    slices: &[Bar],
    format: Option<Format>,
    zone: Zone,
    held: Option<&str>,
    k: &Kit,
) -> El {
    // Scaling first avoids overflowing the total even for very large finite figures.
    let max = slices.iter().map(|s| s.value).fold(0.0_f64, f64::max);
    if max == 0.0 {
        return weak("No figures", k);
    }
    let total: f64 = slices.iter().map(|s| s.value / max).sum();
    let colors = [
        k.c.bg_accent,
        k.c.success.fg,
        k.c.warning.fg,
        k.c.danger.fg,
        k.c.info.fg,
        k.c.text_accent,
        k.c.text_weak,
        k.c.text_faint,
    ];
    let mut shape = Shape::new().view_box(100.0, 100.0);
    let mut angle = -std::f64::consts::FRAC_PI_2;
    let mut legend = col().w_full().min_w(0.0).gap(4.0).role("list");
    let mut labels = Vec::new();
    let whole =
        matches!(format, Some(Format::Money)) && slices.iter().any(|s| s.value.abs() >= 100.0);
    for (i, slice) in slices.iter().enumerate() {
        let dims = held.is_some_and(|held| held != slice.name);
        let color = if dims { dimmed(colors[i]) } else { colors[i] };
        let share = slice.value / max / total;
        // Each arc is at most a half circle, including the single-slice case.
        for _ in 0..2 {
            let next = angle + share * std::f64::consts::PI;
            if next > angle {
                let point =
                    |radius: f64, a: f64| (50.0 + radius * a.cos(), 50.0 + radius * a.sin());
                let (x1, y1) = point(48.0, angle);
                let (x2, y2) = point(48.0, next);
                let (x3, y3) = point(28.0, next);
                let (x4, y4) = point(28.0, angle);
                let path = format!(
                    "M{x1} {y1} A48 48 0 0 1 {x2} {y2} L{x3} {y3} A28 28 0 0 0 {x4} {y4} Z"
                );
                shape = shape.fill_svg(&path, color);
            }
            angle = next;
        }
        let label = format!(
            "{}: {} ({}%)",
            slice.name,
            figure_with_money(slice.value, format, zone, whole),
            plain(share * 100.0)
        );
        labels.push(label.clone());
        legend = legend.child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .role("listitem")
                .child(el().w(10.0).h(10.0).fill(color))
                .child(wrapped(label).font(k.ty.body).color(if dims {
                    k.c.text_faint
                } else {
                    k.c.text_base
                })),
        );
    }
    col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(
            el().w(160.0)
                .h(160.0)
                .role("img")
                .label(labels.join("; "))
                .shape(shape),
        )
        .child(legend)
}
