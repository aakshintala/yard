//! Canonical failure identity and matching. No verdict policy or effects.

/// Prefix of a stale quarantine entry, which names no failing test.
pub const STALE_QUARANTINE: &str = "stale quarantine entry ";

/// Whether a failure belongs to the branch's stale quarantine entries.
pub fn is_stale_quarantine(failure: &str) -> bool {
    failure.starts_with(STALE_QUARANTINE)
}

/// Whether a failure names only a job or check, not a test. A module such as
/// `job::t` still names a test; verdict job entries are classified by their
/// containing record, not guessed from their text.
pub fn names_no_test(failure: &str) -> bool {
    ["job:", "check:"].iter().any(|prefix| {
        failure
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.starts_with(':'))
    })
}

/// Suffix marking a failing target of a fixes_main ticket.
pub const FIXES_MAIN_TARGET: &str = " (fixes_main target)";

/// The test from `<workflow>/<job>: <binary> <test>`, without the target
/// suffix. Job names may contain spaces. Other entries remain their own identity.
pub fn identity(entry: &str) -> &str {
    let entry = entry.strip_suffix(FIXES_MAIN_TARGET).unwrap_or(entry);
    match entry.split_once(": ") {
        Some((head, rest)) if head.contains('/') => {
            rest.split_once(' ').map_or(entry, |(_, test)| test)
        }
        _ => entry,
    }
}

/// Match a fixes_main target literally or as the last module path components.
pub fn is_target(targets: &[String], test: &str) -> bool {
    targets
        .iter()
        .any(|t| t == test || test.ends_with(&format!("::{t}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Wrong identities group unrelated failures or hide a target's failure.
    #[test]
    fn identities_preserve_non_tests_and_strip_only_verdict_decoration() {
        assert_eq!(
            identity("yard/test (linux): yard store::slow (fixes_main target)"),
            "store::slow"
        );
        for entry in [
            "store::slow",
            "job:yard/test",
            "yard/clippy ended failure",
            "stale quarantine entry scripts/quarantine/yard/old",
        ] {
            assert_eq!(identity(entry), entry);
        }
        assert!(is_stale_quarantine(
            "stale quarantine entry scripts/quarantine/yard/old"
        ));
        assert!(!is_stale_quarantine("yard/test: yard store::slow"));
    }

    #[test]
    fn only_job_and_check_markers_name_no_test() {
        for entry in ["job:yard/test", "check:owner/repo"] {
            assert!(names_no_test(entry));
        }
        for entry in ["job::test", "check::test", "store::slow"] {
            assert!(!names_no_test(entry));
        }
    }

    #[test]
    fn targets_match_whole_trailing_path_components() {
        let targets = vec!["store::slow".to_string()];
        assert!(is_target(&targets, "store::slow"));
        assert!(is_target(&targets, "tests::store::slow"));
        assert!(!is_target(&targets, "other_store::slow"));
        assert!(!is_target(&targets, "store::slowest"));
    }
}
