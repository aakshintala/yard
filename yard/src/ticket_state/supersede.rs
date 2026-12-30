//! How reviews of one head and node supersede each other's findings
//! (review-rounds.md, section 1i).

use super::position::Facts;
use crate::ticket_state::values::ReviewKind;
use crate::types::{CommitSha, FindingId};

/// The newest review of one kind, `review` node and head ([`Facts::last_reviews`]):
/// the head it read and the findings it raised.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LastReview {
    pub(crate) kind: ReviewKind,
    pub(crate) node: String,
    pub(crate) commit: CommitSha,
    pub(crate) findings: Vec<FindingId>,
}

impl Facts {
    /// A review of `kind` at `node` read `commit` and raised `findings`. The
    /// findings the newest earlier review of that kind and node at the same
    /// head raised, and this one did not, are closed as superseded: for good,
    /// as a settled one is, so no verify counts or reopens them. A review of
    /// another head closes nothing; a head change already runs every review
    /// again (`clear_reviews`) and a verify judges the old findings. Nor does
    /// a review close what was raised before a `ticket.placed`.
    pub(super) fn supersede(
        &mut self,
        kind: ReviewKind,
        node: &str,
        commit: &CommitSha,
        findings: &[FindingId],
    ) {
        let at = self
            .last_reviews
            .iter()
            .position(|last| last.kind == kind && last.node == node && &last.commit == commit);
        if let Some(last) = at.map(|at| self.last_reviews.remove(at)) {
            let gone: Vec<FindingId> = last
                .findings
                .into_iter()
                .filter(|id| !findings.contains(id) && self.open_findings.contains(id))
                .collect();
            self.open_findings.retain(|id| !gone.contains(id));
            self.surveyor.retain(|id| !gone.contains(id));
            self.left_open.retain(|(id, _)| !gone.contains(id));
            self.settled.extend(gone);
        }
        self.last_reviews.push(LastReview {
            kind,
            node: node.to_string(),
            commit: commit.clone(),
            findings: findings.to_vec(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket_state::Event;
    use crate::types::{JobId, ReviewId};

    fn sha(s: &str) -> CommitSha {
        CommitSha(s.to_string())
    }

    fn review(job: i64, commit: &str, node: Option<&str>, findings: &[i64]) -> Event {
        Event::Reviewed {
            job: JobId(job),
            review: ReviewId(job),
            commit: sha(commit),
            findings: findings.iter().copied().map(FindingId).collect(),
            kind: ReviewKind::Code,
            causes: Vec::new(),
            node: node.map(str::to_string),
        }
    }

    #[test]
    fn a_later_review_of_the_same_head_and_node_with_no_findings_leaves_none_open() {
        let events = [review(3, "c1", None, &[1, 2]), review(4, "c1", None, &[])];
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, Vec::new());
        assert_eq!(facts.settled, [FindingId(1), FindingId(2)]);
    }

    #[test]
    fn the_newest_review_of_a_head_keeps_its_own_findings_open() {
        let events = [
            review(3, "c1", Some("code_review"), &[1, 2]),
            review(4, "c1", None, &[3]),
        ];
        assert_eq!(Facts::fold(&events).open_findings, [FindingId(3)]);
    }

    #[test]
    fn returning_to_an_earlier_head_supersedes_that_heads_review_not_the_newer_ones() {
        let events = [
            review(3, "c1", None, &[1]),
            review(4, "c2", None, &[2]),
            review(5, "c1", None, &[]),
        ];
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, [FindingId(2)]);
        assert_eq!(facts.settled, [FindingId(1)]);
    }

    #[test]
    fn a_review_after_a_placement_keeps_the_findings_raised_before_it() {
        let events = [
            review(3, "c1", None, &[1]),
            Event::TicketPlaced {
                after_job: Some(JobId(3)),
                node: "code_review".to_string(),
                by: "flywheel".to_string(),
                decision: "D-1-1".to_string(),
            },
            review(4, "c1", None, &[]),
        ];
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, [FindingId(1)]);
        assert_eq!(facts.settled, Vec::new());
    }

    #[test]
    fn a_review_of_another_node_at_the_same_head_keeps_the_findings() {
        let events = [
            review(3, "c1", Some("standards"), &[1]),
            review(4, "c1", Some("spec"), &[]),
        ];
        assert_eq!(Facts::fold(&events).open_findings, [FindingId(1)]);
    }

    #[test]
    fn a_review_of_a_new_head_keeps_the_old_heads_findings_and_reviews_run_again() {
        let mut events = vec![review(3, "c1", None, &[1])];
        events.push(Event::WorktreeMoved { commit: sha("h1") });
        let moved = Facts::fold(&events);
        assert_eq!(moved.reviewed_nodes, Vec::<String>::new());
        assert_eq!(moved.open_findings, [FindingId(1)]);
        events.push(review(4, "h1", None, &[]));
        let facts = Facts::fold(&events);
        assert_eq!(facts.open_findings, [FindingId(1)]);
        assert_eq!(facts.settled, Vec::new());
    }
}
