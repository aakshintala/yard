//! The fix job's claims: its final text holds one line per finding it was
//! sent, `F-<id>: FIXED <file>:<line> <test>` or `F-<id>: NOT FIXED <why>`.

use crate::types::FindingId;

/// The claim line the report holds for each of `sent`, in order: the last
/// `F-<id>:` line for that id, or `None` when there is none.
pub fn claims(report: &str, sent: &[FindingId]) -> Vec<(FindingId, Option<String>)> {
    let lines: Vec<(FindingId, &str)> = report.lines().filter_map(claim_line).collect();
    sent.iter()
        .map(|id| {
            let line = lines.iter().rev().find(|(of, _)| of == id);
            (*id, line.map(|(_, line)| line.to_string()))
        })
        .collect()
}

/// Of `sent`, the ids the report does not claim fixed: no line, or a line
/// that is not `FIXED`.
pub fn unclaimed(report: &str, sent: &[FindingId]) -> Vec<FindingId> {
    claims(report, sent)
        .into_iter()
        .filter(|(_, line)| !line.as_deref().is_some_and(fixed))
        .map(|(id, _)| id)
        .collect()
}

/// Whether a claim line says `FIXED`.
pub fn fixed(line: &str) -> bool {
    claim_line(line).is_some_and(|(_, line)| {
        let rest = line
            .split_once(':')
            .map_or("", |(_, rest)| rest)
            .trim_start();
        rest == "FIXED" || rest.starts_with("FIXED ")
    })
}

/// The finding id a line claims and the line, trimmed, when it starts
/// `F-<id>:`.
fn claim_line(line: &str) -> Option<(FindingId, &str)> {
    let line = line.trim();
    let (id, _) = line.strip_prefix("F-")?.split_once(':')?;
    Some((FindingId(id.parse().ok()?), line))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENT: [FindingId; 2] = [FindingId(3), FindingId(5)];

    #[test]
    fn a_line_for_each_finding_leaves_none_unclaimed() {
        let report = "Done.\n\nF-3: FIXED src/a.rs:9 a_fifth_item_is_kept\n\
                      F-5: FIXED docs/x.md:4 no test: a doc line\nSTATUS: DONE\n";
        assert_eq!(unclaimed(report, &SENT), Vec::new());
        let claims = claims(report, &SENT);
        assert_eq!(
            claims[0].1.as_deref(),
            Some("F-3: FIXED src/a.rs:9 a_fifth_item_is_kept")
        );
    }

    #[test]
    fn a_missing_line_or_not_fixed_is_unclaimed() {
        let report = "F-5: NOT FIXED the finding is wrong: see a.rs:3\n";
        assert_eq!(unclaimed(report, &SENT), SENT.to_vec());
        let report = "F-3: FIXED src/a.rs:9 t\nF-5: FIXEDish\nF-50: FIXED b.rs:1 t\n";
        assert_eq!(unclaimed(report, &SENT), vec![FindingId(5)]);
    }

    #[test]
    fn the_last_line_for_a_finding_is_its_claim() {
        let report = "F-3: NOT FIXED yet\nF-3: FIXED src/a.rs:9 t\nF-5: FIXED b.rs:1 t\n";
        assert_eq!(unclaimed(report, &SENT), Vec::new());
    }
}
