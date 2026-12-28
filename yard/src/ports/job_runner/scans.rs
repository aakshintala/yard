//! The scans a local check's log names as failed (t-1531): a script that runs
//! quick rule scans ends with `<script>: failed: scan:<name> ...`, as yard's
//! `repo-checks.sh` and `console/contract.sh` do, so a failure that names no
//! test still has a name.
//!
//! Holds: reading those names, and a failed scan's own output lines, from a
//! check's log.
//!
//! Edit it for: how a check's log names a failed scan or shows its output.

/// What starts a failed scan's name.
pub(crate) const SCAN: &str = "scan:";

/// Each `scan:<name>` on a `<script>: failed: scan:<name> ...` line of `log`,
/// once. A line with anything else after `failed:` names none.
pub(crate) fn failed_scans(log: &str) -> Vec<String> {
    let mut scans: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some((script, names)) = line.trim_end().split_once(": failed: ") else {
            continue;
        };
        let named = |name: &str| name.strip_prefix(SCAN).is_some_and(|name| !name.is_empty());
        if script.is_empty() || script.contains(' ') || !names.split(' ').all(named) {
            continue;
        }
        for name in names.split(' ') {
            if !scans.iter().any(|scan| scan == name) {
                scans.push(name.to_string());
            }
        }
    }
    scans
}

/// The lines of `log` the scan `scan` printed, its file and line findings
/// among them. For a script that prints each scan's result after its output
/// (`<script>.sh: <name>: FAILED ...`), the lines since the result before it,
/// that result included; else the lines `<name>.sh: ...` starts. Every line is
/// given, however many: a finding cut here may be in no other part of a brief.
pub(crate) fn scan_output<'a>(log: &'a str, scan: &str) -> Vec<&'a str> {
    let name = scan.strip_prefix(SCAN).unwrap_or(scan);
    let lines: Vec<&str> = log.lines().collect();
    let failed = format!(".sh: {name}: FAILED");
    match lines.iter().position(|line| line.contains(&failed)) {
        Some(end) => {
            let boundary = |line: &&str| {
                line.starts_with("local-check: ")
                    || line.starts_with("check-tests.sh: ")
                    || line.contains(".sh: ")
                        && (line.contains(": ok, ") || line.contains(": FAILED (exit "))
            };
            let start = lines[..end]
                .iter()
                .rposition(boundary)
                .map_or(0, |at| at + 1);
            lines[start..=end].to_vec()
        }
        None => {
            let own = format!("{name}.sh: ");
            let done = format!("{name}.sh: failed: ");
            lines
                .into_iter()
                .filter(|line| line.starts_with(&own) && !line.starts_with(&done))
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "local-check: repo-checks: sh yard/scripts/repo-checks.sh\n\
        repo-checks.sh: deploy: ok, 0.10 s\n\
        yard/tests/restarts.rs:322: hermetic finding\n\
        repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s\n\
        repo-checks.sh: features: ok, 0.20 s\n\
        repo-checks.sh: failed: scan:hermetic\n\
        local-check: contract: bash console/contract.sh\n\
        contract.sh: fixtures/tickets/t-49.json: missing park.unparks\n\
        contract.sh: failed: scan:contract\n\
        local-check: contract failed 1s\n";

    #[test]
    fn each_failed_scan_is_named_once() {
        assert_eq!(failed_scans(LOG), ["scan:hermetic", "scan:contract"]);
        assert_eq!(
            failed_scans("a.sh: failed: scan:x scan:y\na.sh: failed: scan:x\n"),
            ["scan:x", "scan:y"]
        );
        for line in [
            "a.sh: failed: hermetic",
            "a.sh: failed: scan:",
            "test a: failed: scan:x",
            "a.sh: failed: scan:x and more",
        ] {
            assert!(failed_scans(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn a_scans_output_is_its_own_findings() {
        assert_eq!(
            scan_output(LOG, "scan:hermetic"),
            [
                "yard/tests/restarts.rs:322: hermetic finding",
                "repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s",
            ]
        );
        assert_eq!(
            scan_output(LOG, "scan:contract"),
            ["contract.sh: fixtures/tickets/t-49.json: missing park.unparks"]
        );
    }

    /// As `check-tests.sh` prints a rerun: tests first, then each scan alone.
    #[test]
    fn a_rerun_scans_output_leaves_out_what_ran_before_it() {
        let log = "test store::b ... FAILED\n\
            check-tests.sh: scan:hermetic\n\
            a.rs:1: finding\n\
            repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s\n\
            repo-checks.sh: failed: scan:hermetic\n\
            check-tests.sh: failed: scan:hermetic\n";
        assert_eq!(failed_scans(log), ["scan:hermetic"]);
        assert_eq!(
            scan_output(log, "scan:hermetic"),
            [
                "a.rs:1: finding",
                "repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s",
            ]
        );
    }
}
