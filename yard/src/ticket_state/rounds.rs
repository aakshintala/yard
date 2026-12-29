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
pub(crate) const PAST_MAX_ROUND: &str = "is past max_round";

/// A pipeline node's `limit`: the round from which each new round alerts
/// the roles, the round that parks with `reason` unless acknowledged.
/// `per_unpark` is how many rounds one acknowledgement admits, `None` for
/// every later one; `max_round` the last round a ticket may start, past
/// which it parks and no acknowledgement admits another (pipeline.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub alert: Option<u32>,
    pub park: u32,
    pub(crate) reason: super::step::ParkReason,
    pub(crate) per_unpark: Option<u32>,
    pub(crate) max_round: Option<u32>,
}

impl Limit {
    /// Today's round rule (contracts.md): the `fix` node's limit in the
    /// default pipeline.
    pub(crate) const ROUNDS: Limit = Limit {
        alert: Some(ALERT_AT),
        park: STOP_AT,
        reason: super::step::ParkReason::RoundLimit,
        per_unpark: None,
        max_round: None,
    };

    /// The default `fix_ci` node's limit: every round counts, a blocked
    /// one too (ci-throughput.md, section 3).
    pub(crate) const FIX_CI: Limit = Limit {
        alert: Some(3),
        park: 5,
        reason: super::step::ParkReason::CiFailed,
        per_unpark: None,
        max_round: None,
    };

    /// About to start `round` under this limit.
    pub(crate) fn starting(self, round: u32, acknowledged: bool) -> Rounds {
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
    pub(crate) fn starting_admitted(self, round: u32, admitted_from: Option<u32>) -> Rounds {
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
    pub(crate) fn past_max(self, round: u32) -> bool {
        self.max_round.is_some_and(|max| round > max)
    }

    /// What a park before `round`, past `max_round`, says: the words an
    /// unpark's refusal looks for, and what to do instead.
    pub(crate) fn past_max_seen(self, round: u32) -> String {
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
    pub(crate) round: u32,
    /// True when this round is about to start and the roles must be alerted.
    pub(crate) alert: bool,
    /// True when this round must not start.
    pub(crate) stop: bool,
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
    #[cfg(test)]
    pub(crate) fn starting(round: u32, acknowledged: bool) -> Rounds {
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

    #[test]
    fn with_neither_key_one_acknowledgement_admits_every_later_round() {
        let limit = Limit::ROUNDS;
        assert!(limit.starting_admitted(6, None).stop);
        assert!((6..=20).all(|n| !limit.starting_admitted(n, Some(6)).stop));
        assert!((6..=20).all(|n| !limit.starting_admitted(n, Some(1)).stop));
    }

    #[test]
    fn per_unpark_admits_that_many_rounds_and_max_round_none_past_it() {
        let limit = Limit {
            alert: None,
            park: 3,
            reason: super::super::step::ParkReason::RoundLimit,
            per_unpark: Some(1),
            max_round: Some(4),
        };
        let stops = |from| -> Vec<bool> {
            (1..=5)
                .map(|n| limit.starting_admitted(n, from).stop)
                .collect()
        };
        assert_eq!(stops(None), [false, false, true, true, true]);
        assert_eq!(stops(Some(3)), [false, false, false, true, true]);
        assert_eq!(stops(Some(4)), [false, false, false, false, true]);
        assert_eq!(stops(Some(5)), [false, false, false, false, true]);
    }
}
