//! Stacked page bars, with a shared scale, a themed legend and spoken figures.

use rune::{El, col, el, row};
use rune_kit::Kit;

use super::{figure_with_money, weak};
use crate::client::page::{Format, Series};
use crate::profile::Zone;

type Hover<S> = std::rc::Rc<dyn Fn(&mut S, Option<usize>)>;

pub(super) fn draw<S: 'static>(
    figures: (&[String], &[Series]),
    format: Option<Format>,
    zone: Zone,
    horizontal: bool,
    place: (f32, &str),
    k: &Kit,
    interaction: (Option<usize>, Hover<S>),
) -> El {
    let (width, at) = place;
    let (hovered, on_hover) = interaction;
    let (labels, series) = figures;
    let whole = matches!(format, Some(Format::Money))
        && series
            .iter()
            .flat_map(|s| &s.values)
            .any(|v| v.abs() >= 100.0);
    let colors = [
        k.c.text_accent,
        k.c.success.fg,
        k.c.warning.fg,
        k.c.danger.fg,
        k.c.text_base,
        k.c.text_muted,
        k.c.border_base,
        k.c.text_faint,
    ];
    // Divide before summing: finite input can otherwise overflow even f64.
    let unit = series
        .iter()
        .flat_map(|s| &s.values)
        .copied()
        .fold(0.0_f64, f64::max);
    let totals: Vec<f64> = (0..labels.len())
        .map(|i| {
            if unit == 0.0 {
                0.0
            } else {
                series.iter().map(|s| s.values[i] / unit).sum()
            }
        })
        .collect();
    let max = totals.iter().copied().fold(0.0_f64, f64::max);
    let extent = if horizontal {
        (width - 24.0).max(1.0)
    } else {
        150.0
    };
    let bar_width = ((width - 24.0) / labels.len() as f32).max(1.0);
    let mut root = col().w_full().min_w(0.0).gap(8.0);
    let mut legend = col().key(format!("{at}.legend")).gap(4.0);
    for (i, s) in series.iter().enumerate() {
        legend = legend.child(
            row()
                .gap(6.0)
                .child(el().w(10.0).h(10.0).fill(colors[i]).a11y_hidden())
                .child(weak(&s.name, k)),
        );
    }
    root = root.child(legend);
    if let Some(i) = hovered.filter(|&i| i < labels.len()) {
        let readout = format!(
            "{}: {}",
            labels[i],
            series
                .iter()
                .map(|s| format!(
                    "{} {}",
                    s.name,
                    figure_with_money(s.values[i], format, zone, whole)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        root = root.child(col().key(format!("{at}.readout")).child(weak(&readout, k)));
    }
    let clear = on_hover.clone();
    root = root.on_hover_change(move |s: &mut S, inside, _| {
        if !inside {
            clear(s, None);
        }
    });
    let mut bars = if horizontal {
        col().w_full().gap(8.0)
    } else {
        row().w_full()
    };
    bars = bars.key(format!("{at}.bars"));
    for (i, label) in labels.iter().enumerate() {
        let said = format!(
            "{}: {}",
            label,
            series
                .iter()
                .map(|s| format!(
                    "{} {}",
                    s.name,
                    figure_with_money(s.values[i], format, zone, whole)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut segments = if horizontal {
            row().h(16.0)
        } else {
            col().w(bar_width).h(150.0).justify_end()
        };
        let order: Vec<usize> = if horizontal {
            (0..series.len()).collect()
        } else {
            (0..series.len()).rev().collect()
        };
        for j in order {
            let fraction = if unit == 0.0 || max == 0.0 {
                0.0
            } else {
                series[j].values[i] / unit / max
            };
            let length = (fraction * f64::from(extent)) as f32;
            let segment = el()
                .fill(colors[j])
                .key(format!("{at}.segment.{i}.{j}"))
                .a11y_hidden();
            segments = segments.child(if horizontal {
                segment.w(length).h(16.0)
            } else {
                segment.w(bar_width).h(length)
            });
        }
        let hover = on_hover.clone();
        let bar = col()
            .on_hover(move |s: &mut S| hover(s, Some(i)))
            .min_w(0.0)
            .label(said)
            .role("img")
            .child(segments)
            .child(weak(label, k));
        bars = bars.child(if horizontal {
            bar.w_full()
        } else {
            bar.w(bar_width)
        });
    }
    root.child(bars)
}
