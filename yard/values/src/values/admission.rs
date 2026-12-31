//! Shared lane standing and wait classification. Storage supplies persisted facts;
//! scheduling owns capacities and starts, never these interpretations.

/// How a held ticket stands with the lane cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It holds a lane.
    Taking,
    /// A park or a spend stop has no release after it: it keeps its claim
    /// and takes no lane.
    Parked,
    /// An unpark followed its last park or spend stop and no run has
    /// started since, whatever else was recorded after the unpark, or it
    /// holds a `quota:<step>` condition its last pass left it waiting on, or
    /// its open wait holds no lane (a `no_model` wait, models.md section 4,
    /// and the refusal that replaces it), or it waits on a
    /// `host:<name>:harness` condition: it needs a lane, and takes none until
    /// its pass starts.
    Waiting,
    /// It waits on GitHub's checks, a merge hold or an overlapping ticket
    /// and gave its lane up (worker.md section 6a): claimed, not stopped, its
    /// open row `ci`, `ci_queued`, or `merge` with cause `merge_hold` or
    /// `overlap`, with no lane. The row is the only record, so a restart counts it the same. It
    /// needs no free lane: its pass takes one back, over the cap if need be.
    Released,
}

/// Persisted lane facts supplied by storage, in admission priority order.
/// Later facts need not be read when a stop, slot wait or released wait already
/// decides the result; this lets the store retain its existing short circuits.
#[derive(Debug, Default)]
pub struct LaneFacts {
    pub stopped: bool,
    pub slot_waiting: bool,
    pub released: bool,
    pub harness_waiting: bool,
    pub no_lane: bool,
    pub unpark_pending: bool,
    pub quota_waiting: bool,
}

impl LaneFacts {
    /// How these facts count against the lane cap, shared by all readers.
    pub fn standing(&self) -> Standing {
        if self.stopped {
            Standing::Parked
        } else if self.slot_waiting {
            Standing::Waiting
        } else if self.released {
            Standing::Released
        } else if self.harness_waiting || self.no_lane || self.unpark_pending || self.quota_waiting
        {
            Standing::Waiting
        } else {
            Standing::Taking
        }
    }
}

/// Whether a merge wait gives its lane up while its hold or overlap stands.
pub fn off_lane_at_merge(reason: &str, cause: Option<&str>) -> bool {
    reason == "merge" && matches!(cause, Some("merge_hold" | "overlap"))
}

/// Whether a wait is on GitHub checks and may give its lane up.
pub fn on_checks(reason: &str) -> bool {
    ["ci", "ci_queued"].contains(&reason)
}
