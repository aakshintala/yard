//! Passive transcript accounting; filesystem observation stays outside values.

/// A session's transcript size in tokens: the context its last turn read as
/// the harness reported it, or, when it reported none, the bytes the
/// session's runs wrote over 4, marked an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptSize {
    pub tokens: u64,
    pub estimated: bool,
}

impl TranscriptSize {
    /// The size from what a run reported: its last turn's context when the
    /// harness gave one, else `bytes` over 4, an estimate. `None` when
    /// neither is known.
    pub fn of_run(last_context: Option<u64>, bytes: Option<u64>) -> Option<Self> {
        match (last_context, bytes) {
            (Some(tokens), _) => Some(Self {
                tokens,
                estimated: false,
            }),
            (None, Some(bytes)) => Some(Self {
                tokens: bytes / 4,
                estimated: true,
            }),
            (None, None) => None,
        }
    }

    /// The size of a session after a run that resumed it, from the size it
    /// had before: a reported context is the whole transcript; an estimate
    /// adds the run's own bytes to what the session had, reported or
    /// estimated, and the sum is an estimate.
    pub fn after_resume(before: Option<Self>, run: Option<Self>) -> Option<Self> {
        match (before, run) {
            (Some(before), Some(run)) if run.estimated => Some(Self {
                tokens: before.tokens.saturating_add(run.tokens),
                estimated: true,
            }),
            (_, Some(run)) => Some(run),
            (before, None) => before,
        }
    }
}
