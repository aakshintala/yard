//! A finding's severity, the notes a review records beside its blocking
//! findings (review-rounds.md, section 1j).

use serde::{Deserialize, Serialize};

use super::Cause;

/// A finding's weight, chosen by the reviewer (review-rounds.md, section
/// 1j). Stored in `findings.severity`; NULL there, from a finding recorded
/// before the column, and a finding given none, read as
/// [`Severity::Blocks`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Severity {
    /// The change breaks something it claims or touches, loses data, opens
    /// a security hole, or has no test for a claim: it goes to a fix and
    /// holds the merge.
    #[default]
    Blocks,
    /// Anything else: naming, structure, style, a better way. Posted on the
    /// PR; never a fix.
    Note,
}

/// What [`Store::record_review_marked`] records beside a review's blocking
/// findings.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Marks<'a> {
    /// The places in the blocking findings of those marked `blocks_main`.
    pub(crate) blocks_main: &'a [usize],
    /// The review's brief did not ask about red main.
    pub(crate) unasked: bool,
    /// The review's notes, each with its cause.
    pub(crate) notes: &'a [(String, Cause)],
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::store::testing::ticket;
    use crate::store::{FindingState, Store};
    use crate::store::{Held, ReviewKind};
    use crate::values::clock::fake::FakeClock;
    use crate::values::ids::{CommitSha, FindingId, ReviewId, Timestamp};
    use crate::values::runner::JobKind;

    fn reviewed(review: ReviewId, findings: &[FindingId]) -> serde_json::Result<(String, Value)> {
        let payload = json!({"review": review, "findings": findings});
        Ok(("review.done".to_string(), payload))
    }

    fn texts(items: &[&str]) -> Vec<(String, Cause)> {
        let cause = Cause::Implementation;
        items.iter().map(|text| (text.to_string(), cause)).collect()
    }

    #[test]
    fn notes_are_kept_apart_from_the_open_findings_and_counted_by_query() {
        let path = crate::store::testing::temp_path("severity-notes.db");
        let remove = |path: &std::path::Path| {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
            }
        };
        remove(&path);
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock).unwrap();
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap().id;
        let lease = Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        let commit = CommitSha("c1".to_string());
        let notes = texts(&["a.rs:3 name it `count`", "b.rs:9 split this"]);
        let marks = Marks {
            notes: &notes,
            ..Marks::default()
        };
        let blocking = texts(&["a.rs:1 off by one"]);
        let (_, ids) = store
            .record_review_marked(
                held,
                ReviewKind::Code,
                &commit,
                job,
                &blocking,
                marks,
                reviewed,
            )
            .unwrap();
        // Only the blocking finding is open and reaches `review.done`.
        assert_eq!(ids.len(), 1);
        let open = store.open_findings(id).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].body, "a.rs:1 off by one");
        assert_eq!(store.finding_counts(id).unwrap(), (1, 0));
        let all = store.findings(id).unwrap();
        assert_eq!(all.len(), 3);
        assert!(
            all.iter()
                .filter(|f| f.state == FindingState::Noted)
                .count()
                == 2
        );
        // A later pass records one note of its own.
        let marks = Marks {
            notes: &notes[..1],
            ..Marks::default()
        };
        let behaviour = ReviewKind::Behaviour;
        store
            .record_review_marked(held, behaviour, &commit, job, &[], marks, reviewed)
            .unwrap();
        // A finding from before the column has no severity: it reads as blocks.
        store
            .conn
            .execute(
                "UPDATE findings SET severity = NULL WHERE id = ?1",
                [ids[0].0],
            )
            .unwrap();
        let rows = store
            .query(
                "SELECT reviews.kind, COALESCE(findings.severity, 'blocks') AS severity,
                        count(*) AS n
                 FROM findings JOIN reviews ON reviews.id = findings.review_id
                 GROUP BY 1, 2 ORDER BY 1, 2",
            )
            .unwrap();
        assert_eq!(
            rows.rows,
            vec![
                vec![json!("behaviour"), json!("note"), json!(1)],
                vec![json!("code"), json!("blocks"), json!(1)],
                vec![json!("code"), json!("note"), json!(2)],
            ]
        );
        drop(store);
        remove(&path);
    }
}
