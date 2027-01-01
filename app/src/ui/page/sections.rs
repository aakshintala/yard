//! Two-column table sections: stable column assignment and measured vertical placement.

use std::collections::HashMap;

use rune::{El, col};

use super::{Draw, PageView, table};
use crate::client::page::Part;

/// A table-only section is a heading followed by one table and no other part.
fn table_section(parts: &[Part], i: usize) -> bool {
    matches!(parts.get(i), Some(Part::Heading { .. }))
        && matches!(parts.get(i + 1), Some(Part::Table { .. }))
        && (i + 2 == parts.len() || matches!(parts.get(i + 2), Some(Part::Heading { .. })))
}

/// Assign sections once, using their original row counts rather than later filtered counts.
pub(super) fn prepare(parts: &[Part], at: &str, sections: &mut HashMap<String, (usize, f32)>) {
    let mut i = 0;
    while i < parts.len() {
        if table_section(parts, i) {
            let mut heights = [0.0_f32; 2];
            while table_section(parts, i) {
                let key = format!("{at}.{i}");
                if let Part::Table { rows, .. } = &parts[i + 1] {
                    let count = rows.as_ref().map_or(0, Vec::len).min(21) as f32;
                    let estimate = 72.0 + (count * 32.0).min(420.0);
                    let (column, height) = *sections
                        .entry(key)
                        .or_insert_with(|| (usize::from(heights[1] < heights[0]), estimate));
                    heights[column] += height + 32.0;
                }
                i += 2;
            }
            continue;
        }
        match &parts[i] {
            Part::Fold { parts, .. } => prepare(parts, &format!("{at}.{i}"), sections),
            Part::Timeline {
                items: Some(items), ..
            } => {
                for (j, event) in items.iter().enumerate() {
                    prepare(&event.parts, &format!("{at}.{i}.{j}"), sections);
                }
            }
            _ => (),
        }
        i += 1;
    }
}

impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    /// Draws a run in file order, positioning each section using its measured height.
    pub(super) fn table_sections(
        &self,
        parts: &[Part],
        at: &str,
        start: usize,
    ) -> Option<(El, usize)> {
        if self.width < 940.0 || !table_section(parts, start) {
            return None;
        }
        let mut end = start;
        let width = (self.width - 32.0) / 2.0;
        while table_section(parts, end) {
            end += 2;
        }
        let view = (self.get)(self.s);
        let fits = end - start >= 4
            && (start..end).step_by(2).all(|index| {
                let Part::Table { columns, .. } = &parts[index + 1] else {
                    return false;
                };
                columns.iter().map(table::base_width).sum::<f32>() <= width
                    && view.sections.contains_key(&format!("{at}.{index}"))
            });
        if !fits {
            return None;
        }
        let mut heights = [0.0_f32; 2];
        let mut layout = col().w_full().min_w(0.0);
        let draw = Draw { width, ..*self };
        for index in (start..end).step_by(2) {
            let key = format!("{at}.{index}");
            let (column, estimate) = view.sections[&key];
            let height = view.section_heights.get(&key).copied().unwrap_or(estimate);
            let top = heights[column];
            heights[column] += height + 32.0;
            let get_mut = self.get_mut;
            let measure_key = key.clone();
            let section = col()
                .w(width)
                .min_w(0.0)
                .child(draw.part(&parts[index], key))
                .child(
                    col()
                        .w_full()
                        .pt(8.0)
                        .child(draw.part(&parts[index + 1], format!("{at}.{}", index + 1))),
                )
                .on_layout_tx(move |s: &mut S, [_, _, _, height], tx| {
                    let view = get_mut(s);
                    if view
                        .section_heights
                        .get(&measure_key)
                        .is_some_and(|old| (old - height).abs() < 0.5)
                    {
                        tx.live_only();
                    } else {
                        view.section_heights.insert(measure_key.clone(), height);
                    }
                })
                .absolute(column as f32 * (width + 32.0), top);
            layout = layout.child(section);
        }
        Some((
            col()
                .w_full()
                .pt(32.0)
                .child(layout.h((heights[0].max(heights[1]) - 32.0).max(0.0))),
            end,
        ))
    }
}
