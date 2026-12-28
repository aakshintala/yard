//! Whether a failed CI job only repeats the failure of a job it needs, read
//! from its log, so that one failure files one flaky ticket
//! (`docs/design/ci-throughput.md`, section 1).

use super::{is_log_timestamp, without_colour};

/// Whether every error in `log` follows from a job in `named`, the other
/// failed jobs of the same attempt that are named, not succeeding. A matrix
/// job is named `<id> (<part>)` and needed as `<id>`. Each step's lines start
/// at its `##[group]Run` line. False for a log with no such error.
pub(super) fn only_needed_jobs_failed(log: &str, named: &[&str]) -> bool {
    let mut steps = vec![Vec::new()];
    for line in log.lines() {
        let line = without_colour(line);
        let line = match line.split_once(' ') {
            Some((stamp, rest)) if is_log_timestamp(stamp) => rest.to_string(),
            _ => line,
        };
        if line.starts_with("##[group]Run ") {
            steps.push(Vec::new());
        }
        if let Some(step) = steps.last_mut() {
            step.push(line);
        }
    }
    let is_named = |id: &str| {
        named.iter().any(|job| {
            job.strip_prefix(id)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
        })
    };
    let (mut explained, mut merge_failed) = (false, false);
    for step in steps {
        if !step.iter().any(|line| line.starts_with("##[error]")) {
            continue;
        }
        let merge: Vec<&str> = step
            .iter()
            .filter_map(|line| line.strip_prefix("merge-parts: error: "))
            .collect();
        let quarantine: Vec<&str> = step
            .iter()
            .filter_map(|line| line.strip_prefix("quarantine-skips: error: "))
            .collect();
        let needed: Vec<&str> = step
            .iter()
            .filter_map(|line| {
                line.strip_suffix(": failure")
                    .or_else(|| line.strip_suffix(": cancelled"))
            })
            .collect();
        if !merge.is_empty() {
            let follows = merge.iter().all(|error| {
                if error.ends_with("test lists, not one: `build` failed") {
                    return is_named("build");
                }
                // `tests (3) <why>`: that very part.
                error
                    .split_once(") ")
                    .is_some_and(|(part, _)| named.contains(&format!("{part})").as_str()))
            });
            if !follows {
                return false;
            }
            (explained, merge_failed) = (true, true);
        } else if !quarantine.is_empty() {
            // The list is missing as a consequence only after a merge that
            // wrote none.
            if !merge_failed
                || !quarantine
                    .iter()
                    .all(|error| error.starts_with("no test list in "))
            {
                return false;
            }
        } else if !needed.is_empty() && needed.iter().all(|id| is_named(id)) {
            explained = true;
        } else {
            return false;
        }
    }
    explained
}
