//! Round counting. A round is one fix and its scoped verify; round `n` is the
//! ticket's `n`th fix. The build and the first review are not a round.

/// From this round on, each new round raises an alert to the roles. The lane
/// keeps working.
pub const ALERT_AT: u32 = 4;

/// From this round on, a new round does not start unless a role has
/// acknowledged.
pub const STOP_AT: u32 = 6;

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
        Rounds {
            round,
            alert: round >= ALERT_AT,
            stop: round >= STOP_AT && !acknowledged,
        }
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
