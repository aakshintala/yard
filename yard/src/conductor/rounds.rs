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

/// A pipeline node's `limit`: the round from which each new round alerts
/// the roles, the round that parks with `reason` unless acknowledged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub alert: Option<u32>,
    pub park: u32,
    pub reason: super::step::ParkReason,
}

impl Limit {
    /// Today's round rule (contracts.md): the `fix` node's limit in the
    /// default pipeline.
    pub const ROUNDS: Limit = Limit {
        alert: Some(ALERT_AT),
        park: STOP_AT,
        reason: super::step::ParkReason::RoundLimit,
    };

    /// The default `fix_ci` node's limit: every round counts, a blocked
    /// one too (ci-throughput.md, section 3).
    pub const FIX_CI: Limit = Limit {
        alert: Some(3),
        park: 5,
        reason: super::step::ParkReason::CiFailed,
    };

    /// About to start `round` under this limit.
    pub fn starting(self, round: u32, acknowledged: bool) -> Rounds {
        Rounds {
            round,
            alert: self.alert.is_some_and(|alert| round >= alert),
            stop: round >= self.park && !acknowledged,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alert_starts_at_round_4_and_repeats() {
        let alerts: Vec<bool> = (1..=7).map(|n| Rounds::starting(n, false).alert).collect();
        assert_eq!(alerts, [false, false, false, true, true, true, true]);
    }

    #[test]
    fn round_6_stops_unless_acknowledged() {
        let stops: Vec<bool> = (1..=7).map(|n| Rounds::starting(n, false).stop).collect();
        assert_eq!(stops, [false, false, false, false, false, true, true]);
        assert!((1..=7).all(|n| !Rounds::starting(n, true).stop));
        assert!(Rounds::starting(6, true).alert);
    }
}
