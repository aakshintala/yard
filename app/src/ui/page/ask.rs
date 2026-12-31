//! What a part is called in a question about it: its own title, label or first words, else its
//! kind.

use crate::client::page::Part;

/// The longest name, in characters.
const LONGEST: usize = 60;

pub(super) fn name(part: &Part) -> String {
    let (words, kind) = match part {
        Part::Empty { title, .. } | Part::Fold { title, .. } => (Some(title), "this part"),
        Part::Heading { text } | Part::Text { text } | Part::Note { text } => {
            (Some(text), "the text")
        }
        Part::Markdown { text } => (Some(text), "the text"),
        Part::Code { text, .. } => (Some(text), "the code"),
        Part::Stats { items, .. } => (
            items.as_ref().and_then(|i| i.first()).map(|i| &i.label),
            "the figures",
        ),
        Part::BarChart { label, .. }
        | Part::DonutChart { label, .. }
        | Part::LineChart { label, .. } => (label.as_ref(), "the chart"),
        Part::Table { columns, .. } => (columns.first().map(|c| &c.title), "the table"),
        Part::Diff { path, .. } => (path.as_ref(), "the diff"),
        Part::Timeline { items, .. } => (
            items.as_ref().and_then(|i| i.first()).map(|i| &i.title),
            "the timeline",
        ),
        Part::Graph { nodes, .. } => (nodes.first().map(|n| &n.title), "the diagram"),
    };
    let line = words
        .and_then(|w| w.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or_default();
    if line.is_empty() {
        return kind.into();
    }
    let short = if line.chars().count() > LONGEST {
        let cut: String = line.chars().take(LONGEST - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        line.to_owned()
    };
    match part {
        Part::Empty { .. }
        | Part::Fold { .. }
        | Part::Heading { .. }
        | Part::Text { .. }
        | Part::Note { .. }
        | Part::Markdown { .. } => format!("“{short}”"),
        _ => format!("{kind} “{short}”"),
    }
}
