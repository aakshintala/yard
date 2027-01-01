//! Approval boundaries for rented lane hosts (machines.md, section 4).
//!
//! Edit it for: deciding whether an operation fits within an existing yes.
//! This module does not grant approval or perform operations: callers must
//! verify the owner's answer to the particular question before saving a yes.
//! The commands that ask are in `machines/asks.rs`; what a machine costs and how
//! long its money lasts is in `machines/cost.rs`; the pass that keeps each
//! machine as yard wants it, and deletes it after its yes, is in
//! `machines/pass.rs`, given what setup needs of `yardd` by
//! `machines/live_setup.rs`, and run by `machines/watcher.rs`
//! through `machines/bounded.rs`, which ends a call to a service that hangs.

pub(crate) mod asks;
mod bounded;
pub(crate) mod cost;
pub(crate) mod live_setup;
pub(crate) mod pass;
pub mod setup;
pub(crate) mod watcher;

/// How a proposed size or plan compares with the one the owner approved.
/// An unknown comparison must never be treated as a reduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Same,
    Smaller,
    Bigger,
    Unknown,
}

/// An operation or change to the terms of one machine's approval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    /// The first creation of the machine covered by the yes.
    FirstMake,
    Start,
    Stop,
    WakeKeepingDisk,
    RejoinNetwork,
    /// Creating a different machine, or recreating one that is gone.
    AnotherMachine,
    Delete,
    Terms {
        size: Change,
        plan: Change,
        old_hourly: f64,
        new_hourly: f64,
        old_storage: f64,
        new_storage: f64,
        old_limit: f64,
        new_limit: f64,
    },
}

/// The separate owner question needed, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewYes {
    Spend,
    Deletion,
}

/// Decide the question needed for an operation on an already approved machine.
/// Invalid or unknown prices cannot authorize spending without a new yes.
pub fn new_yes(request: Request) -> Option<NewYes> {
    use NewYes::{Deletion, Spend};
    use Request::*;
    match request {
        FirstMake | Start | Stop | WakeKeepingDisk | RejoinNetwork => None,
        AnotherMachine => Some(Spend),
        Delete => Some(Deletion),
        Terms {
            size,
            plan,
            old_hourly,
            new_hourly,
            old_storage,
            new_storage,
            old_limit,
            new_limit,
        } => {
            let amounts = [
                old_hourly,
                new_hourly,
                old_storage,
                new_storage,
                old_limit,
                new_limit,
            ];
            if amounts.iter().any(|n| !n.is_finite() || *n < 0.0)
                || matches!(size, Change::Bigger | Change::Unknown)
                || matches!(plan, Change::Bigger | Change::Unknown)
                || new_hourly > old_hourly
                || new_storage > old_storage
                || new_limit > old_limit
            {
                Some(Spend)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms() -> Request {
        Request::Terms {
            size: Change::Same,
            plan: Change::Same,
            old_hourly: 0.036,
            new_hourly: 0.036,
            old_storage: 0.0,
            new_storage: 0.0,
            old_limit: 40.0,
            new_limit: 40.0,
        }
    }

    #[test]
    fn approved_operations_and_separate_questions() {
        for action in [
            Request::FirstMake,
            Request::Start,
            Request::Stop,
            Request::WakeKeepingDisk,
            Request::RejoinNetwork,
        ] {
            assert_eq!(new_yes(action), None, "{action:?}");
        }
        assert_eq!(new_yes(Request::AnotherMachine), Some(NewYes::Spend));
        assert_eq!(new_yes(Request::Delete), Some(NewYes::Deletion));
    }

    #[test]
    fn higher_or_unknown_terms_require_spend_approval() {
        let Request::Terms {
            old_hourly,
            old_storage,
            old_limit,
            ..
        } = terms()
        else {
            unreachable!()
        };
        let make = |size, plan, hourly, storage, limit| Request::Terms {
            size,
            plan,
            old_hourly,
            new_hourly: hourly,
            old_storage,
            new_storage: storage,
            old_limit,
            new_limit: limit,
        };
        for request in [
            make(Change::Bigger, Change::Same, 0.036, 0.0, 40.0),
            make(Change::Unknown, Change::Same, 0.036, 0.0, 40.0),
            make(Change::Same, Change::Bigger, 0.036, 0.0, 40.0),
            make(Change::Same, Change::Unknown, 0.036, 0.0, 40.0),
            make(Change::Same, Change::Same, 0.04, 0.0, 40.0),
            make(Change::Same, Change::Same, 0.036, 1.0, 40.0),
            make(Change::Same, Change::Same, 0.036, 0.0, 41.0),
            make(Change::Same, Change::Same, f64::NAN, 0.0, 40.0),
        ] {
            assert_eq!(new_yes(request), Some(NewYes::Spend), "{request:?}");
        }
        assert_eq!(new_yes(terms()), None);
        assert_eq!(
            new_yes(make(Change::Smaller, Change::Smaller, 0.03, 0.0, 30.0)),
            None
        );
    }
}
