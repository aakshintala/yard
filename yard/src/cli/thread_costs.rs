//! The text of `yard activation cost --threads` (`docs/design/roles.md`
//! section 6).
//!
//! Holds: How the view by owner thread reads.
//!
//! Edit it for: What the view prints. What it counts is in
//! `store/thread_costs.rs`.

use crate::store::{MOVE_REASONS, ThreadCosts};

pub(super) fn thread_cost_lines(report: &ThreadCosts) -> String {
    let usd = |cost: Option<f64>| cost.map_or("-".to_string(), |cost| format!("${cost:.2}"));
    let list = |items: Vec<String>| match items.is_empty() {
        true => "-".to_string(),
        false => items.join(", "),
    };
    let by_model = report
        .cost_by_model
        .iter()
        .map(|(model, cost)| format!("{model} ${cost:.2}"))
        .collect();
    let by_reason = MOVE_REASONS
        .iter()
        .map(|&reason| {
            let count = report.moved_by_reason.get(reason).copied().unwrap_or(0);
            format!("{reason} {count}")
        })
        .collect();
    let share = report
        .moved_share
        .map_or("-".to_string(), |share| format!("{:.0}%", share * 100.0));
    let picks = report
        .picks
        .iter()
        .map(|(pick, count)| format!("{pick} {count}"))
        .collect();
    let mut lines = vec![
        format!(
            "{} owner threads, first post {} to {}",
            report.role, report.from, report.to
        ),
        format!(
            "threads {}, cost ${:.2}, per thread mean {} median {}",
            report.threads,
            report.cost_usd,
            usd(report.mean_cost_usd),
            usd(report.median_cost_usd)
        ),
        format!("cost by model: {}", list(by_model)),
        format!("started on a cheaper model: {}", report.started_cheaper),
        format!(
            "moved up: {} ({share} of threads): {}",
            report.moved,
            list(by_reason)
        ),
        format!("with a pick: {}: {}", report.picked, list(picks)),
        format!("runs later than the span: {}", report.later_runs),
        format!("runs with no cost recorded: {}", report.cost_missing),
        format!(
            "not tied to a thread: {} runs, ${:.2}",
            report.not_tied.runs, report.not_tied.cost_usd
        ),
    ];
    lines.extend(report.rows.iter().map(|row| {
        let moved = row
            .moved
            .as_ref()
            .map(|reason| format!(", moved up: {reason}"));
        let pick = row.pick.as_ref().map(|pick| format!(", pick {pick}"));
        format!(
            "thread P-{} {}: ${:.2}, {} runs{}{}",
            row.root,
            row.day,
            row.cost_usd,
            row.runs,
            moved.unwrap_or_default(),
            pick.unwrap_or_default()
        )
    }));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ThreadRow;

    #[test]
    fn each_thread_is_printed_with_its_own_cost() {
        let report = ThreadCosts {
            rows: vec![ThreadRow {
                root: 812,
                day: "2026-12-01".into(),
                runs: 2,
                cost_usd: 3.5,
                moved: Some("asked".into()),
                ..ThreadRow::default()
            }],
            ..ThreadCosts::default()
        };
        let text = thread_cost_lines(&report);
        assert_eq!(
            text.lines().last(),
            Some("thread P-812 2026-12-01: $3.50, 2 runs, moved up: asked")
        );
    }
}
