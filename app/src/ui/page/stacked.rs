//! Stacked page bars, with a shared scale, a themed legend and spoken figures.

use rune::{El, col, el, row};
use rune_kit::Kit;

use super::bars::dimmed;
use super::holds::{Marks, target};
use super::{figure_with_money, weak};
use crate::client::page::{Format, Series};
use crate::profile::Zone;

type Hover<S> = std::rc::Rc<dyn Fn(&mut S, Option<usize>)>;

/// `all` are its series with nothing held, which settle how it writes money and its height.
/// `marks` are those of its bars and of its legend's entries, when they can be pressed.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw<S: 'static>(
    figures: (&[String], &[Series]),
    all: &[Series],
    format: Option<Format>,
    zone: Zone,
    horizontal: bool,
    place: (f32, &str),
    k: &Kit,
    interaction: (Option<usize>, Hover<S>),
    marks: Option<(Marks, Marks)>,
) -> El {
    let (width, at) = place;
    let (hovered, on_hover) = interaction;
    let (labels, series) = figures;
    let whole = matches!(format, Some(Format::Money))
        && series
            .iter()
            .chain(all)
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
    let said = |series: &[Series], i: usize| {
        let figures: Vec<String> = series
            .iter()
            .map(|s| {
                let figure = figure_with_money(s.values[i], format, zone, whole);
                format!("{} {figure}", s.name)
            })
            .collect();
        format!("{}: {}", labels[i], figures.join(", "))
    };
    let color = |bar: Option<usize>, j: usize| {
        let dims = marks.as_ref().is_some_and(|(bars, entries)| {
            bar.is_some_and(|i| bars.dims(&labels[i])) || entries.dims(&series[j].name)
        });
        if dims { dimmed(colors[j]) } else { colors[j] }
    };
    let mut root = col().w_full().min_w(0.0).gap(8.0);
    let mut legend = col().key(format!("{at}.legend")).gap(4.0);
    for (i, s) in series.iter().enumerate() {
        let entry = row()
            .gap(6.0)
            .child(el().w(10.0).h(10.0).fill(color(None, i)).a11y_hidden())
            .child(weak(&s.name, k));
        legend = legend.child(match &marks {
            Some((_, entries)) => {
                let total = figure_with_money(s.values.iter().sum(), format, zone, whole);
                let entry = entry
                    .key(format!("{at}.entry.{i}"))
                    .w_full()
                    .min_h(target())
                    .center_y();
                (entries.press)(entry, &s.name, format!("{}: {total}", s.name))
            }
            None => entry,
        });
    }
    root = root.child(legend);
    let readout = hovered
        .filter(|&i| i < labels.len())
        .map(|i| weak(&said(series, i), k));
    if marks.is_some() {
        // Kept as tall as its longest, so that pointing at a bar never moves it from under a press.
        let height = (0..labels.len())
            .flat_map(|i| [said(series, i), said(all, i)])
            .map(|said| rune::text::measure(&said, &[], k.ty.small, Some(width)).1)
            .fold(0.0_f32, f32::max);
        let readout = col().w_full().min_h(height).children(readout);
        root = root.child(readout.key(format!("{at}.readout")));
    } else if let Some(readout) = readout {
        root = root.child(col().key(format!("{at}.readout")).child(readout));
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
                .fill(color(Some(i), j))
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
            .child(segments)
            .child(weak(label, k));
        let bar = match &marks {
            Some((bars, _)) => {
                let bar = bar.key(format!("{at}.mark.{i}")).min_h(target());
                (bars.press)(bar, label, said(series, i))
            }
            None => bar.label(said(series, i)).role("img"),
        };
        bars = bars.child(if horizontal {
            bar.w_full()
        } else {
            bar.w(bar_width)
        });
    }
    root.child(bars)
}
