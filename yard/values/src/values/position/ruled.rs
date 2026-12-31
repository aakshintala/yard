//! A ticket's facts as its repo's review rule reads them (`review`,
//! repo-policy.md sections 1 and 3).
//!
//! The record and its fold hold what happened, whatever the rule; the rule in
//! force is laid over them each time they are read, so a change of it holds at
//! the next read, in both directions, and writes nothing.
//!
//! Edit it for: What a review rule makes of a record.

use std::borrow::Cow;

use super::{Facts, Shape};
use crate::values::ids::FindingId;
use crate::values::pipeline::{NodeType, Pipeline, SECOND_REVIEW};

/// Which reviews of a head a repo's rule wants and counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewAsk {
    /// Every review the pipeline has, by whichever model gave it.
    #[default]
    Any,
    /// As `Any`, and one that ran on an author's model family does not count.
    Different,
    /// None but a second review for named paths and its verifies.
    Off,
}

impl Shape {
    /// The same ticket under a repo that asks for `review`.
    pub fn asking(self, review: ReviewAsk) -> Shape {
        Shape { review, ..self }
    }

    /// `facts` as the ticket's review rule reads them. Reading them so twice
    /// changes nothing more.
    pub fn ruled<'f>(&self, facts: &'f Facts) -> Cow<'f, Facts> {
        let same = match self.review {
            ReviewAsk::Different => facts.author_family_nodes.is_empty(),
            ask => facts.review == ask,
        };
        if same {
            return Cow::Borrowed(facts);
        }
        let mut ruled = facts.clone();
        self.rule(&mut ruled);
        Cow::Owned(ruled)
    }

    /// Lay the ticket's review rule over `facts`, as the record gave them.
    pub fn rule(&self, facts: &mut Facts) {
        facts.review = self.review;
        match self.review {
            ReviewAsk::Any => {}
            ReviewAsk::Different => {
                let own = &facts.author_family_nodes;
                facts
                    .reviewed_nodes
                    .retain(|node| node == SECOND_REVIEW || !own.contains(node));
            }
            ReviewAsk::Off => facts.without_ordinary_reviews(self.pipeline),
        }
    }
}

impl Facts {
    /// Every review node but the second review's reads as done, with nothing
    /// found: what is left open, unverified or owed is the second review's.
    fn without_ordinary_reviews(&mut self, pipeline: &Pipeline) {
        let second: Vec<FindingId> = self
            .raised_under
            .iter()
            .filter(|(node, _)| node == SECOND_REVIEW && pipeline.node(node).is_some())
            .map(|(_, id)| *id)
            .collect();
        self.open_findings.retain(|id| second.contains(id));
        self.surveyor.retain(|id| second.contains(id));
        self.beside.retain(|id| second.contains(id));
        self.unquoted.retain(|id| second.contains(id));
        self.left_open.retain(|(id, _)| second.contains(id));
        self.placed_reviews
            .retain(|placed| placed.node == SECOND_REVIEW);

        // A fix is owed a verify when the second review read the code before
        // it. A fix of anything else has no reader left to wait for.
        let read_head = self
            .last_reviews
            .iter()
            .any(|last| last.node == SECOND_REVIEW && Some(&last.commit) == self.head.as_ref());
        let read = self.reviewed_nodes.iter().any(|node| node == SECOND_REVIEW);
        self.fix_unverified &= !self.open_findings.is_empty() || (read && !read_head);

        // No review of the resolution alone runs, so a second review that
        // came before it reads the head again.
        if !self.resolution.is_empty() && !self.fix_unverified && !read_head {
            self.reviewed_nodes.retain(|node| node != SECOND_REVIEW);
        }
        self.resolution.clear();

        for node in &pipeline.nodes {
            if matches!(node.kind, NodeType::Review(_))
                && node.name != SECOND_REVIEW
                && !self.reviewed_nodes.contains(&node.name)
            {
                self.reviewed_nodes.push(node.name.clone());
            }
        }
    }
}
