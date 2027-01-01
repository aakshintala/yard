//! Donut charts for page shares, drawn with theme colours and a text legend. On a page whose
//! parts share rows each slice and each legend line is a button (`holds.rs`).

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;

use rune::shape::Shape;
use rune::{El, col, el, row};
use rune_kit::Kit;

use super::bars::dimmed;
use super::holds::{Marks, target};
use super::{figure_with_money, plain, weak, wrapped};
use crate::client::page::{Bar, Format};
use crate::profile::Zone;

/// The chart's side in points.
const SIDE: f32 = 160.0;
/// The ring's edges, in a view box 100 wide.
const INNER: f64 = 28.0;
const OUTER: f64 = 48.0;

/// Where a slice starts and ends, clockwise from the top in radians.
type Arc = (f64, f64);

fn point(radius: f64, angle: f64) -> (f64, f64) {
    let angle = angle - FRAC_PI_2;
    (50.0 + radius * angle.cos(), 50.0 + radius * angle.sin())
}

/// The slice at a point of the chart, in points from its top left corner.
fn slice_at(arcs: &[Arc], x: f32, y: f32) -> Option<usize> {
    let (x, y) = (f64::from(x / SIDE) - 0.5, f64::from(y / SIDE) - 0.5);
    let radius = x.hypot(y) * 100.0;
    let angle = x.atan2(-y).rem_euclid(TAU);
    let within = |&(start, end): &Arc| angle >= start && angle < end;
    let on_ring = (INNER..=OUTER).contains(&radius);
    on_ring.then(|| arcs.iter().position(within)).flatten()
}

/// The left, top, width and height that a slice takes of the chart, in points.
fn bounds((start, end): Arc) -> [f32; 4] {
    let quarters = (0..=4).map(|n| f64::from(n) * FRAC_PI_2);
    let mut points = vec![point(INNER, start), point(INNER, end)];
    let edge = quarters.filter(|a| *a > start && *a < end);
    points.extend(edge.chain([start, end]).map(|a| point(OUTER, a)));
    let (mut low, mut high) = ((100.0_f64, 100.0_f64), (0.0_f64, 0.0_f64));
    for (x, y) in points {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    [low.0, low.1, high.0 - low.0, high.1 - low.1].map(|n| n as f32 * SIDE / 100.0)
}

/// `marks`, when the slices can be pressed, also says which are dimmed. With every slice at 0 there
/// is no ring, and the legend stays when its lines can be pressed.
pub(super) fn draw(
    slices: &[Bar],
    format: Option<Format>,
    zone: Zone,
    marks: Option<&Marks>,
    at: &str,
    k: &Kit,
) -> El {
    // Scaling first avoids overflowing the total even for very large finite figures.
    let max = slices.iter().map(|s| s.value).fold(0.0_f64, f64::max);
    if max == 0.0 && (marks.is_none() || slices.is_empty()) {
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
    let mut angle = 0.0;
    let mut arcs: Vec<Arc> = Vec::new();
    let mut legend = col().w_full().min_w(0.0).gap(4.0);
    legend = legend.role(if marks.is_some() { "group" } else { "list" });
    let mut labels = Vec::new();
    let whole =
        matches!(format, Some(Format::Money)) && slices.iter().any(|s| s.value.abs() >= 100.0);
    for (i, slice) in slices.iter().enumerate() {
        let dims = marks.is_some_and(|marks| marks.dims(&slice.name));
        let color = if dims { dimmed(colors[i]) } else { colors[i] };
        let share = if max > 0.0 {
            slice.value / max / total
        } else {
            0.0
        };
        let start = angle;
        // Each arc is at most a half circle, including the single-slice case.
        for _ in 0..2 {
            let next = angle + share * PI;
            if next > angle {
                let (x1, y1) = point(OUTER, angle);
                let (x2, y2) = point(OUTER, next);
                let (x3, y3) = point(INNER, next);
                let (x4, y4) = point(INNER, angle);
                let path = format!(
                    "M{x1} {y1} A48 48 0 0 1 {x2} {y2} L{x3} {y3} A28 28 0 0 0 {x4} {y4} Z"
                );
                shape = shape.fill_svg(&path, color);
            }
            angle = next;
        }
        arcs.push((start, angle));
        let label = format!(
            "{}: {} ({}%)",
            slice.name,
            figure_with_money(slice.value, format, zone, whole),
            plain(share * 100.0)
        );
        labels.push(label.clone());
        let ink = if dims { k.c.text_faint } else { k.c.text_base };
        let line = row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(el().w(10.0).h(10.0).fill(color))
            .child(wrapped(label.clone()).font(k.ty.body).color(ink));
        legend = legend.child(match marks {
            Some(marks) => {
                let line = line.key(format!("{at}.entry.{i}"));
                marks.press(line.min_h(target()).center_y(), &slice.name, label)
            }
            None => line.role("listitem"),
        });
    }
    let chart = el().w(SIDE).h(SIDE).label(labels.join("; ")).shape(shape);
    let chart = match marks {
        Some(_) if max == 0.0 => weak("No figures", k),
        Some(marks) => chart
            .role("group")
            .children(slice_marks(slices, &arcs, labels, marks, at)),
        None => chart.role("img"),
    };
    col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(chart)
        .child(legend)
}

/// A button over each slice that shows. Their boxes lie over each other, so a pointer presses the
/// slice under it whichever box it lands in, and nothing beside the ring.
fn slice_marks(
    slices: &[Bar],
    arcs: &[Arc],
    labels: Vec<String>,
    marks: &Marks,
    at: &str,
) -> Vec<El> {
    let names: Rc<[String]> = slices.iter().map(|slice| slice.name.clone()).collect();
    let all: Rc<[Arc]> = arcs.into();
    let shown = labels.into_iter().enumerate();
    let shown = shown.filter(|(i, _)| arcs[*i].1 > arcs[*i].0);
    shown
        .map(|(i, said)| {
            let [x, y, w, h] = bounds(arcs[i]);
            let button = el()
                .key(format!("{at}.mark.{i}"))
                .pin(Some(x), Some(y), None, None)
                .w(w)
                .h(h);
            let (names, all) = (Rc::clone(&names), Rc::clone(&all));
            let pick = move |px, py| slice_at(&all, x + px, y + py).map(|i| names[i].clone());
            marks.press_at(button, &slices[i].name, said, Box::new(pick))
        })
        .collect()
}
