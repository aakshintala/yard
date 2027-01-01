//! Upright page bars whose values fit in their individual slots. Bars that can be pressed are
//! in `press_bars.rs`, which draws these too.

use rune::{Color, El, col, el, text};
use rune_kit::Kit;

use super::figure_with_money;
use super::holds::Marks;
use crate::client::page::{Bar, Format};
use crate::profile::Zone;

/// The colour of a mark beside the one held or pointed at, as in Rune's charts.
pub(super) fn dimmed(color: Color) -> Color {
    color.alpha(color.a * 0.45)
}

/// Leave four points between the kit's readout and its half-line-high axis overhang.
pub(super) fn space_hover(drawing: El, horizontal: bool, k: &Kit) -> El {
    if horizontal {
        drawing
    } else {
        drawing.gap(4.0 + k.text_size(8.0))
    }
}

/// Whether a chart writes its money in whole dollars.
pub(super) fn whole_money(bars: &[Bar], format: Option<Format>) -> bool {
    matches!(format, Some(Format::Money)) && bars.iter().any(|b| b.value.abs() >= 100.0)
}

/// Returns no drawing when even one value of `all`, the bars with nothing held, needs the
/// chart's hover readout instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn labelled(
    bars: &[Bar],
    all: &[Bar],
    format: Option<Format>,
    zone: Zone,
    width: f32,
    at: &str,
    k: &Kit,
    marks: Option<&Marks>,
) -> Option<El> {
    let slot = width / bars.len() as f32;
    let whole = whole_money(bars, format) || whole_money(all, format);
    let said = |b: &Bar| figure_with_money(b.value, format, zone, whole);
    let fits = |v: &str| rune::text::measure(v, &[], k.ty.small, None).0 + 4.0 <= slot;
    if !all.iter().all(|b| fits(&said(b))) {
        return None;
    }
    let values: Vec<String> = bars.iter().map(said).collect();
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
    let mut drawing = col().w(width).h(height).key(at.to_owned());
    drawing = drawing.role(if marks.is_some() { "group" } else { "list" });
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
        let said = format!("{}: {}", bar.name, value);
        // Filtering can lengthen a figure, as when it leaves only the negative rows.
        let value = match fits(&value) {
            true => text(value).single_line(),
            false => text(value).max_w(slot).truncate(),
        };
        let fill = match marks {
            Some(marks) if marks.dims(&bar.name) => dimmed(k.c.text_accent),
            _ => k.c.text_accent,
        };
        let item = col().w(slot).h(height).absolute(left, 0.0);
        let item = match marks {
            Some(marks) => (marks.press)(item.key(format!("{at}.mark.{i}")), &bar.name, said),
            None => item.role("listitem").label(said),
        };
        let item = item
            .child(
                el().key(format!("{at}.bar.{i}"))
                    .absolute((slot - bar_width) / 2.0, top)
                    .w(bar_width)
                    .h((y - zero).abs())
                    .fill(fill)
                    .a11y_hidden(),
            )
            .child(
                col()
                    .absolute(0.0, label_y)
                    .w(slot)
                    .items_center()
                    .child(value.font(k.ty.small).color(k.c.text_base).a11y_hidden()),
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
