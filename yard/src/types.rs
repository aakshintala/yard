//! Ids and small value types that every module shares.

use std::fmt;
use std::str::FromStr;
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
    pub fn plus(self, duration: Duration) -> Timestamp {
        let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        Timestamp(self.0.saturating_add(millis))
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
