//! Ids and small value types that every module shares.
//!
//! Holds: Ids (`TicketId`, `IssueNumber`, `PrNumber`, row ids), `CommitSha`,
//! `Timestamp` (Unix milliseconds).
//!
//! Edit it for: A new shared id. Additions only.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A ticket's own id, written `t-<n>`. It is never derived from a GitHub
/// number, and no GitHub number is derived from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct TicketId(pub i64);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a ticket id (expected t-<n>)")]
pub struct BadTicketId(pub String);

impl fmt::Display for TicketId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "t-{}", self.0)
    }
}

impl FromStr for TicketId {
    type Err = BadTicketId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.strip_prefix("t-")
            .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|digits| digits.parse().ok())
            .filter(|number| *number > 0)
            .map(TicketId)
            .ok_or_else(|| BadTicketId(text.to_string()))
    }
}

impl From<TicketId> for String {
    fn from(id: TicketId) -> String {
        id.to_string()
    }
}

impl TryFrom<String> for TicketId {
    type Error = BadTicketId;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

macro_rules! number_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub i64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

number_id!(
    /// A GitHub issue number. Issues and PRs share one number space on GitHub,
    /// so this is a different type from [`PrNumber`] and from [`TicketId`].
    IssueNumber
);
number_id!(
    /// A GitHub pull request number.
    PrNumber
);
number_id!(
    /// A row in the store's `runs` table.
    RunId
);
number_id!(
    /// A row in the store's `jobs` table.
    JobId
);
number_id!(
    /// A row in the store's `reviews` table.
    ReviewId
);
number_id!(
    /// A row in the store's `findings` table.
    FindingId
);

/// A git commit id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CommitSha(pub String);

impl fmt::Display for CommitSha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A ticket's review tier: how much review its change gets. Ordered from the
/// least to the most review, so the effective tier is the larger of two.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Small,
    #[default]
    Normal,
    Deep,
}

impl Tier {
    /// Every tier, least review first.
    pub const ALL: [Tier; 3] = [Tier::Small, Tier::Normal, Tier::Deep];
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self {
            Tier::Small => "small",
            Tier::Normal => "normal",
            Tier::Deep => "deep",
        };
        f.write_str(word)
    }
}

/// A ticket's priority (`docs/design/order.md`, section 2). Ordered from the
/// first to start to the last, so the higher of two levels is the smaller.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Urgent,
    #[default]
    Normal,
    Low,
}

impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self {
            Priority::Urgent => "urgent",
            Priority::Normal => "normal",
            Priority::Low => "low",
        };
        f.write_str(word)
    }
}

/// Milliseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub(crate) fn plus(self, duration: Duration) -> Timestamp {
        let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        Timestamp(self.0.saturating_add(millis))
    }
}

/// What a merge call knows of the merge lock its caller holds: whether the
/// lock's keeper has given up on it, and until when the lease it last wrote
/// runs (`Store::keep_merge_lock`). The keeper and the holder write it, the
/// merge call reads it before it sends a request (`GitHub::merge_unless_lost`).
#[derive(Debug)]
pub struct LockWatch {
    lost: AtomicBool,
    expires_at: AtomicI64,
}

impl LockWatch {
    /// A watch on a lock whose lease ends at `expires_at`.
    pub(crate) fn new(expires_at: Timestamp) -> Arc<LockWatch> {
        Arc::new(LockWatch {
            lost: AtomicBool::new(false),
            expires_at: AtomicI64::new(expires_at.0),
        })
    }

    /// A watch on a lock nothing renews and nothing can take: never lost,
    /// its lease never ends.
    pub(crate) fn unbounded() -> Arc<LockWatch> {
        LockWatch::new(Timestamp(i64::MAX))
    }

    /// The keeper cannot keep the lock.
    pub(crate) fn lose(&self) {
        self.lost.store(true, Ordering::SeqCst);
    }

    pub(crate) fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// The lease was written to end at `to`. A write that ends earlier than
    /// one already known changes nothing.
    pub(crate) fn extend(&self, to: Timestamp) {
        self.expires_at.fetch_max(to.0, Ordering::SeqCst);
    }

    /// True when the lock is not lost and its lease has more than `span`
    /// left at `now`: a request that takes up to `span` ends under the lock.
    pub(crate) fn holds_for(&self, now: Timestamp, span: Duration) -> bool {
        !self.lost() && self.expires_at.load(Ordering::SeqCst) > now.plus(span).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_id_round_trips_as_text() {
        assert_eq!("t-12".parse(), Ok(TicketId(12)));
        assert_eq!(TicketId(12).to_string(), "t-12");
        assert_eq!(serde_json::json!(TicketId(12)), serde_json::json!("t-12"));
    }

    #[test]
    fn ticket_id_rejects_anything_but_t_and_a_positive_number() {
        for text in ["12", "t-", "t-0", "t--3", "t-+3", "T-3", "t-3a", "#3"] {
            assert_eq!(
                text.parse::<TicketId>(),
                Err(BadTicketId(text.to_string())),
                "{text}"
            );
        }
    }
}
