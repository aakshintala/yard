//! The notes on a fix's evidence. A fix gives its evidence in its form's
//! `evidence` field, one entry per finding of at most 20 lines, which
//! `yard job end` checks (`docs/design/pipeline.md`, section 3). The
//! conductor records each entry on its finding (`finding.evidence`) and
//! notes on `fix.done` an entry it did not keep: one for a finding the fix
//! was not sent. The other cases are those of the `EVIDENCE` blocks fixes
//! gave before forms, and stay readable on their records
//! (review-rounds.md, section 3).

use serde::{Deserialize, Serialize};

use crate::values::ids::FindingId;

/// What became of evidence yard did not keep as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Case {
    /// The finding had more than one block: the last was kept. Only a fix
    /// from before forms gives this.
    Repeated,
    /// The finding was not one the job was sent: the evidence is ignored.
    NotSent,
    /// The block ran past 20 lines and was cut. Only a fix from before forms
    /// gives this: a form refuses it.
    Cut,
    /// The block had no text. Only a fix from before forms gives this.
    Empty,
}

impl Case {
    /// The note as the verify is shown it.
    pub(crate) fn says(self) -> &'static str {
        match self {
            Case::Repeated => "the fix gave more than one EVIDENCE block; the last is shown",
            Case::NotSent => {
                "the fix gave evidence for it though it was not sent it; it was ignored"
            }
            Case::Cut => "the fix's EVIDENCE block ran past 20 lines and was cut",
            Case::Empty => "the fix's EVIDENCE block was empty, so it is no evidence",
        }
    }
}

/// A note on one finding's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub(crate) finding: FindingId,
    pub(crate) case: Case,
}
