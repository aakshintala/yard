//! A page's big numbers, in equal columns, each with its trend. Edit it for how they look.

use rune::shape::Shape;
use rune::{El, col, el, row};

use super::present::{figure_with_money, weak, wrapped};
use super::{Draw, PageView};
use crate::client::page::{Figure, Format, Stat, Trend};
use crate::ui::theme::page_number;

impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    pub(super) fn stats(&self, items: &[Stat]) -> El {
        let k = self.k;
        let mut all = row().w_full().flex_wrap().gap(12.0);
        let capacity = ((self.width + 12.0) / 172.0).floor().max(1.0) as usize;
        let rows = items.len().div_ceil(capacity);
        let columns = items.len().div_ceil(rows.max(1)).max(1) as f32;
        let column_width = ((self.width - (columns - 1.0) * 12.0) / columns).max(0.0);
        for item in items {
            let whole = matches!(item.format, Some(Format::Money))
                && (matches!(&item.value, Figure::Number(n) if n.abs() >= 100.0)
                    || matches!(&item.trend, Some(Trend::Values(v)) if v.iter().any(|n| n.abs() >= 100.0)));
            let value = match &item.value {
                Figure::Text(t) => t.clone(),
                Figure::Number(n) => figure_with_money(*n, item.format, self.zone, whole),
                Figure::Query(_) | Figure::Shared(_) => "not filled".into(),
            };
            let mut stat = col()
                .w(column_width)
                .min_w(0.0)
                .gap(2.0)
                .child(weak(&item.label, k));
            let mut number = row()
                .min_w(0.0)
                .flex_wrap()
                .gap(8.0)
                .child(wrapped(value).font(page_number(k)).color(k.c.text_base));
            if let Some(Trend::Values(values)) = &item.trend
                && values.len() >= 2
            {
                let scale = values
                    .iter()
                    .fold(0.0_f64, |a, b| a.max(b.abs()))
                    .max(f64::MIN_POSITIVE);
                let scaled: Vec<f64> = values.iter().map(|v| v / scale).collect();
                let min = scaled.iter().copied().fold(f64::INFINITY, f64::min);
                let max = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let points: Vec<[f32; 2]> = scaled
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let x = 2.0 + 76.0 * i as f32 / (scaled.len() - 1) as f32;
                        let y = if min == max {
                            12.0
                        } else {
                            22.0 - (20.0 * (v - min) / (max - min)) as f32
                        };
                        [x, y]
                    })
                    .collect();
                let label = format!(
                    "{} trend: {}",
                    item.label,
                    values
                        .iter()
                        .map(|v| figure_with_money(*v, item.format, self.zone, whole))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                number = number.child(
                    el().w(80.0)
                        .h(24.0)
                        .key(format!("trend-{}", item.label))
                        .label(label)
                        .shape(Shape::new().view_box(80.0, 24.0).stroke(
                            points,
                            2.0,
                            k.c.text_base,
                        )),
                );
            }
            stat = stat.child(number);
            if let Some(hint) = &item.hint {
                stat = stat.child(weak(hint, k));
            }
            all = all.child(stat);
        }
        all
    }
}
