//! Round counting. A round is one fix and its scoped verify; round `n` is the
//! ticket's `n`th fix. The build and the first review are not a round.
//!
//! Holds: `Rounds`, `Limit`.
//!
//! Edit it for: The round brakes.

/// From this round on, each new round raises an alert to the roles. The lane
/// keeps working.
pub const ALERT_AT: u32 = 4;

/// From this round on, a new round does not start unless a role has
/// acknowledged.
pub const STOP_AT: u32 = 6;

/// The words a park past a limit's `max_round` holds in its `seen`: an
/// unpark or `yard ack` of that park is refused (parks.md, "Lift a brake").
pub const PAST_MAX_ROUND: &str = "is past max_round";

/// A pipeline node's `limit`: the round from which each new round alerts
/// the roles, the round that parks with `reason` unless acknowledged.
/// `per_unpark` is how many rounds one acknowledgement admits, `None` for
/// every later one; `max_round` the last round a ticket may start, past
/// which it parks and no acknowledgement admits another (pipeline.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub alert: Option<u32>,
    pub park: u32,
    pub reason: super::step::ParkReason,
    pub per_unpark: Option<u32>,
    pub max_round: Option<u32>,
}

impl Limit {
    /// Today's round rule (contracts.md): the `fix` node's limit in the
    /// default pipeline.
    pub const ROUNDS: Limit = Limit {
        alert: Some(ALERT_AT),
        park: STOP_AT,
        reason: super::step::ParkReason::RoundLimit,
        per_unpark: None,
        max_round: None,
    };

    /// The default `fix_ci` node's limit: every round counts, a blocked
    /// one too (ci-throughput.md, section 3).
    pub const FIX_CI: Limit = Limit {
        alert: Some(3),
        park: 5,
        reason: super::step::ParkReason::CiFailed,
        per_unpark: None,
        max_round: None,
    };

    /// About to start `round` under this limit.
    pub fn starting(self, round: u32, acknowledged: bool) -> Rounds {
        Rounds {
            round,
            alert: self.alert.is_some_and(|alert| round >= alert),
            stop: round >= self.park && !acknowledged,
        }
    }

    /// About to start `round`, the last acknowledgement given when round
    /// `admitted_from` was the next to start (`None`: none given). It admits
    /// `per_unpark` rounds from there, or every later one when unset, and
    /// never a round past `max_round`.
    pub fn starting_admitted(self, round: u32, admitted_from: Option<u32>) -> Rounds {
        let admitted = admitted_from.is_some_and(|from| {
            self.per_unpark
                .is_none_or(|n| round < from.saturating_add(n))
        });
        let mut rounds = self.starting(round, admitted);
        rounds.stop |= self.past_max(round);
        rounds
    }

    /// Whether `round` is past `max_round`: it may not start, whatever
    /// was acknowledged or ruled.
    pub fn past_max(self, round: u32) -> bool {
        self.max_round.is_some_and(|max| round > max)
    }

    /// What a park before `round`, past `max_round`, says: the words an
    /// unpark's refusal looks for, and what to do instead.
    pub fn past_max_seen(self, round: u32) -> String {
        format!(
            "round {round} {PAST_MAX_ROUND} {}: no unpark admits another round; close the \
             ticket, split it, or raise max_round",
            self.max_round.unwrap_or_default()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rounds {
    /// The round the ticket is in, or is about to start. 0 before any fix.
    pub round: u32,
    /// True when this round is about to start and the roles must be alerted.
    pub alert: bool,
    /// True when this round must not start.
    pub stop: bool,
}

impl Rounds {
    /// Inside `round`: nothing to raise.
    pub fn during(round: u32) -> Rounds {
        Rounds {
            round,
            alert: false,
            stop: false,
        }
    }

    /// About to start `round`.
    pub fn starting(round: u32, acknowledged: bool) -> Rounds {
        Limit::ROUNDS.starting(round, acknowledged)
    }
}
