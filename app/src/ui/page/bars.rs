//! Upright page bars whose values fit in their individual slots.

use rune::{El, col, el, text};
use rune_kit::Kit;

use super::figure_with_money;
use crate::client::page::{Bar, Format};
use crate::profile::Zone;

/// Leave four points between the kit's readout and its half-line-high axis overhang.
pub(super) fn space_hover(drawing: El, horizontal: bool, k: &Kit) -> El {
    if horizontal {
        drawing
    } else {
        drawing.gap(4.0 + k.text_size(8.0))
    }
}

/// Returns no drawing when even one value needs the chart's hover readout instead.
pub(super) fn labelled(
    bars: &[Bar],
    format: Option<Format>,
    zone: Zone,
    width: f32,
    at: &str,
    k: &Kit,
) -> Option<El> {
    let slot = width / bars.len() as f32;
    let whole =
        matches!(format, Some(Format::Money)) && bars.iter().any(|b| b.value.abs() >= 100.0);
    let values: Vec<String> = bars
        .iter()
        .map(|b| figure_with_money(b.value, format, zone, whole))
        .collect();
    if values
        .iter()
        .any(|v| rune::text::measure(v, &[], k.ty.small, None).0 + 4.0 > slot)
    {
        return None;
    }
    let height = if width >= 600.0 { 200.0 } else { 160.0 };
    let plot = height - 60.0;
    // Scale before subtraction, so extreme finite figures cannot overflow.
    let unit = bars
        .iter()
        .fold(0.0_f64, |a, b| a.max(b.value.abs()))
        .max(f64::MIN_POSITIVE);
    let low = bars.iter().map(|b| b.value / unit).fold(0.0_f64, f64::min);
    let high = bars.iter().map(|b| b.value / unit).fold(0.0_f64, f64::max);
    let span = (high - low).max(f64::MIN_POSITIVE);
    let zero = if high == low {
        20.0 + plot
    } else {
        20.0 + (high / span) as f32 * plot
    };
    let mut drawing = col().w(width).h(height).key(at.to_owned()).role("list");
    drawing = drawing.child(
        el().absolute(0.0, zero)
            .w(width)
            .h(1.0)
            .fill(k.c.border_weak)
            .a11y_hidden(),
    );
    for (i, (bar, value)) in bars.iter().zip(values).enumerate() {
        let y = if high == low {
            zero
        } else {
            20.0 + ((high - bar.value / unit) / span) as f32 * plot
        };
        let bar_width = (slot * 0.7).min(72.0);
        let left = i as f32 * slot;
        let top = y.min(zero);
        let label_y = if bar.value < 0.0 { y + 2.0 } else { y - 18.0 };
        let name = text(bar.name.clone()).font(k.ty.small).color(k.c.text_weak);
        let name = if rune::text::measure(&bar.name, &[], k.ty.small, None).0 > slot {
            name.w(slot).truncate()
        } else {
            name.single_line()
        };
        let item = col()
            .w(slot)
            .h(height)
            .absolute(left, 0.0)
            .role("listitem")
            .label(format!("{}: {}", bar.name, value))
            .child(
                el().key(format!("{at}.bar.{i}"))
                    .absolute((slot - bar_width) / 2.0, top)
                    .w(bar_width)
                    .h((y - zero).abs())
                    .fill(k.c.text_accent)
                    .a11y_hidden(),
            )
            .child(
                col().absolute(0.0, label_y).w(slot).items_center().child(
                    text(value)
                        .font(k.ty.small)
                        .color(k.c.text_base)
                        .single_line()
                        .a11y_hidden(),
                ),
            )
            .child(
                col()
                    .absolute(0.0, height - 18.0)
                    .w(slot)
                    .items_center()
                    .child(name.a11y_hidden()),
            );
        drawing = drawing.child(item);
    }
    Some(drawing)
}
