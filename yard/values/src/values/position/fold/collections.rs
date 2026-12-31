//! Vector compatibility adapters for keyed finding continuation operations.
//! Keep the event interpretation on the shared operations while the store and
//! its readers continue using Facts' existing vectors.
use super::*;
use crate::values::members::{self, VectorMembers};

impl Facts {
    /// Retain the first node that raised a finding.
    pub(super) fn raise(&mut self, node: &str, findings: &[FindingId]) {
        let mut members = VectorMembers::new(
            &mut self.raised_under,
            |(_, id)| *id,
            |(node, _)| node.clone(),
            |id, node| (node, id),
        );
        for id in findings {
            members::insert_once(&mut members, *id, node.to_string());
        }
    }

    /// Whether `node`'s newest review or verify ran on an author's family.
    pub(super) fn read_by(&mut self, node: &str, job: crate::values::ids::JobId) {
        self.author_family_nodes.retain(|known| known != node);
        if self.author_family_jobs.contains(&job) {
            self.author_family_nodes.push(node.to_string());
        }
    }

    pub(super) fn set_cause(&mut self, finding: FindingId, cause: Cause) {
        members::set(
            &mut VectorMembers::new(
                &mut self.causes,
                |(id, _)| *id,
                |(_, cause)| *cause,
                |id, cause| (id, cause),
            ),
            finding,
            cause,
        );
    }

    pub(super) fn set_evidence(
        &mut self,
        finding: FindingId,
        job: crate::values::ids::JobId,
        text: &str,
    ) {
        members::set(
            &mut VectorMembers::new(
                &mut self.evidence,
                |(id, ..)| *id,
                |(_, job, text)| (*job, text.clone()),
                |id, (job, text)| (id, job, text),
            ),
            finding,
            (job, text.to_string()),
        );
    }
}
