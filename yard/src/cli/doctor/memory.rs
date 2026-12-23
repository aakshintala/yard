//! `yard doctor`'s lines on the running `yardd`'s own memory (t-1495,
//! D-1495-1).
//!
//! Holds: The lines on what `yardd` holds now and at its peak.
//!
//! Edit it for: What doctor says of `yardd`'s memory.

use serde_json::Value;

use crate::memory::{NOW_LIMIT_MB, PEAK_LIMIT_MB};

/// The lines, from the status `yardd` answered or why there is none. A figure
/// over its limit, or one that cannot be read, is a `warn`: it never fails
/// doctor, so it blocks no install.
pub(super) fn lines(status: &Result<Value, String>) -> Vec<String> {
    let figures = status.as_ref().map_err(Clone::clone).and_then(|status| {
        let memory = &status["memory"];
        memory["now_bytes"]
            .as_u64()
            .zip(memory["peak_bytes"].as_u64())
            .ok_or_else(|| "yardd's status does not say".to_string())
    });
    let (now, peak) = match figures {
        Ok((now, peak)) => (now >> 20, peak >> 20),
        Err(why) => return vec![format!("warn yardd memory: not read: {why}")],
    };
    let (held, peaked) = match cfg!(target_os = "macos") {
        true => ("footprint", "footprint since start"),
        false => (
            "of its own",
            "since start, counting file pages too, about 33 MB on the live service",
        ),
    };
    let line = |name: &str, mb: u64, what: &str, limit: u64| {
        let (level, over) = match mb < limit {
            true => ("ok  ", "under"),
            false => ("warn", "over"),
        };
        format!("{level} yardd memory {name}: {mb} MB {what}; {over} the limit of {limit} MB")
    };
    vec![
        line("now", now, held, NOW_LIMIT_MB),
        line("peak", peak, peaked, PEAK_LIMIT_MB),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn status(now_mb: u64, peak_mb: u64) -> Result<Value, String> {
        Ok(json!({"memory": {"now_bytes": now_mb << 20, "peak_bytes": peak_mb << 20}}))
    }

    #[test]
    fn figures_under_the_limits_are_ok_and_over_them_warn() {
        let under = lines(&status(65, 190));
        assert!(
            under[0].starts_with("ok   yardd memory now: 65 MB"),
            "{under:?}"
        );
        assert!(
            under[1].starts_with("ok   yardd memory peak: 190 MB"),
            "{under:?}"
        );
        let over = lines(&status(519, 605));
        assert!(
            over[0].starts_with("warn yardd memory now: 519 MB"),
            "{over:?}"
        );
        assert!(over[0].ends_with("over the limit of 150 MB"), "{over:?}");
        assert!(
            over[1].starts_with("warn yardd memory peak: 605 MB"),
            "{over:?}"
        );
        assert!(over[1].ends_with("over the limit of 300 MB"), "{over:?}");
        #[cfg(target_os = "linux")]
        assert!(over[1].contains("file pages too, about 33 MB"), "{over:?}");
    }

    #[test]
    fn memory_that_cannot_be_read_warns_with_why() {
        let down = lines(&Err("yardd is not answering".to_string()));
        assert_eq!(
            down,
            ["warn yardd memory: not read: yardd is not answering"]
        );
        let old = lines(&Ok(json!({})));
        assert_eq!(
            old,
            ["warn yardd memory: not read: yardd's status does not say"]
        );
    }
}
