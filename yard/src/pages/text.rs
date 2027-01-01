//! Plain-text rendering of validated pages, without evaluating queries.

use super::{BarSource, Cell, Figure, Page, Part, Row, SharedRows, Trend, shared};
use std::collections::BTreeMap;

/// Render page content and identify only actual query-fed figures.
pub fn plain_text(page: &Page) -> Result<String, serde_json::Error> {
    fn cell(value: &Cell) -> String {
        match value {
            Cell::String(s) => s.clone(),
            Cell::Number(n) => n.to_string(),
            Cell::Bool(b) => b.to_string(),
            Cell::Null(()) => String::new(),
        }
    }
    fn source(of: &Option<String>, lines: &mut Vec<String>) {
        if let Some(name) = of {
            lines.push(format!("Filled by query: {name}"));
        }
    }
    fn parts(items: &[Part], data: &BTreeMap<String, SharedRows>, lines: &mut Vec<String>) {
        for part in items {
            // A checked or filled page groups; a part that does not says why.
            let grouped = match shared::grouped(part, data) {
                Ok(grouped) => grouped,
                Err(error) => {
                    lines.push(error);
                    continue;
                }
            };
            let part = grouped.as_ref().unwrap_or(part);
            match part {
                Part::Empty { title, text } => {
                    lines.push(title.clone());
                    if let Some(text) = text {
                        lines.push(text.clone());
                    }
                }
                Part::Heading { text }
                | Part::Text { text }
                | Part::Note { text }
                | Part::Markdown { text }
                | Part::Code { text, .. } => lines.push(text.clone()),
                Part::Fold {
                    title,
                    parts: nested,
                    ..
                } => {
                    lines.push(title.clone());
                    parts(nested, data, lines);
                }
                Part::Stats { items, .. } => {
                    for item in items {
                        match &item.value {
                            Figure::Text(value) => lines.push(format!("{}: {value}", item.label)),
                            Figure::Number(value) => lines.push(format!("{}: {value}", item.label)),
                            Figure::Query(source) => {
                                lines.push(item.label.clone());
                                lines.push(format!("Filled by query: {}", source.query));
                            }
                            Figure::Shared(source) => {
                                lines.push(item.label.clone());
                                lines.push(format!("Filled by query: {}", source.of));
                            }
                        }
                        match &item.trend {
                            Some(Trend::Values(values)) => {
                                if let (Some(first), Some(last)) = (values.first(), values.last()) {
                                    lines.push(format!("Trend: {first} to {last}"));
                                }
                            }
                            Some(Trend::Query(source)) => {
                                lines.push(format!("Trend filled by query: {}", source.query))
                            }
                            None => (),
                        }
                        if let Some(hint) = &item.hint {
                            lines.push(hint.clone());
                        }
                    }
                }
                Part::BarChart {
                    id,
                    label,
                    bars,
                    labels,
                    series,
                    from,
                    of,
                    ..
                } => {
                    lines.push(label.as_ref().unwrap_or(id).clone());
                    source(of, lines);
                    if let Some(source) = from {
                        let query = match source {
                            BarSource::Single(f) => &f.query,
                            BarSource::Stacked(f) => &f.query,
                        };
                        lines.push(format!("Filled by query: {query}"));
                    }
                    if let Some(bars) = bars {
                        for bar in bars {
                            lines.push(format!("{}: {}", bar.name, bar.value));
                        }
                    }
                    if let Some(labels) = labels {
                        lines.push(labels.join(" | "));
                    }
                    if let Some(series) = series {
                        for s in series {
                            lines.push(format!(
                                "{}: {}",
                                s.name,
                                s.values
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(" | ")
                            ));
                        }
                    }
                }
                Part::DonutChart {
                    id,
                    label,
                    slices,
                    from,
                    of,
                    ..
                } => {
                    lines.push(label.as_ref().unwrap_or(id).clone());
                    source(of, lines);
                    if let Some(source) = from {
                        lines.push(format!("Filled by query: {}", source.query));
                    }
                    if let Some(slices) = slices {
                        let max = slices.iter().map(|s| s.value).fold(0.0_f64, f64::max);
                        if max == 0.0 {
                            lines.push("No figures".into());
                        } else {
                            let total: f64 = slices.iter().map(|s| s.value / max).sum();
                            for slice in slices {
                                lines.push(format!(
                                    "{}: {} ({}%)",
                                    slice.name,
                                    slice.value,
                                    (slice.value / max / total * 100.0 * 100.0).round() / 100.0
                                ));
                            }
                        }
                    }
                }
                Part::LineChart {
                    id,
                    label,
                    labels,
                    series,
                    from,
                    of,
                    ..
                } => {
                    lines.push(label.as_ref().unwrap_or(id).clone());
                    source(of, lines);
                    if let Some(source) = from {
                        lines.push(format!("Filled by query: {}", source.query));
                    }
                    if let Some(labels) = labels {
                        lines.push(labels.join(" | "));
                    }
                    if let Some(series) = series {
                        for s in series {
                            lines.push(format!(
                                "{}: {}",
                                s.name,
                                s.values
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(" | ")
                            ));
                        }
                    }
                }
                Part::Table {
                    columns,
                    rows,
                    from,
                    of,
                    ..
                } => {
                    lines.push(
                        columns
                            .iter()
                            .map(|c| c.title.as_str())
                            .collect::<Vec<_>>()
                            .join(" | "),
                    );
                    source(of, lines);
                    if let Some(source) = from {
                        lines.push(format!("Filled by query: {}", source.query));
                    }
                    if let Some(rows) = rows {
                        for row in rows {
                            let values = match row {
                                Row::Array(values) => values.iter().map(cell).collect::<Vec<_>>(),
                                Row::Object(values) => columns
                                    .iter()
                                    .map(|c| values.get(&c.id).map(cell).unwrap_or_default())
                                    .collect(),
                            };
                            lines.push(values.join(" | "));
                        }
                    }
                }
                Part::Diff { path, old, new, .. } => {
                    if let Some(path) = path {
                        lines.push(path.clone());
                    }
                    lines.push(format!("Old: {old}"));
                    lines.push(format!("New: {new}"));
                }
                Part::Timeline { items, from } => {
                    if let Some(source) = from {
                        lines.push(format!("Filled by query: {}", source.query));
                    }
                    if let Some(items) = items {
                        for item in items {
                            lines.push(format!("{}: {}", item.when, item.title));
                            parts(&item.parts, data, lines);
                        }
                    }
                }
                Part::Graph { nodes, edges, .. } => {
                    for node in nodes {
                        lines.push(format!("{}: {}", node.id, node.title));
                        if let Some(subtitle) = &node.subtitle {
                            lines.push(subtitle.clone());
                        }
                    }
                    for edge in edges {
                        lines.push(format!(
                            "{} -> {}{}",
                            edge.from,
                            edge.to,
                            edge.label
                                .as_ref()
                                .map(|s| format!(": {s}"))
                                .unwrap_or_default()
                        ));
                    }
                }
            }
        }
    }
    let mut lines = vec![page.title.clone()];
    if let Some(note) = &page.note {
        lines.push(note.clone());
    }
    parts(&page.parts, &page.data, &mut lines);
    Ok(lines.join("\n"))
}
