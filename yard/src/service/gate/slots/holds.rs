//! Bounded wake handoff and lifecycle logging for otherwise idle build slots.
//! Slot state is changed under its lock; the dispatcher mailbox is notified
//! only after that lock has been released.

use super::*;

const WOKEN_FOR: Duration = Duration::from_secs(15);

pub(super) struct Woken {
    until: Duration,
    again: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Rule {
    AbsentCheck,
    Seeker,
    KeptJob,
}

impl Rule {
    fn name(self) -> &'static str {
        match self {
            Self::AbsentCheck => "absent_check",
            Self::Seeker => "seeker",
            Self::KeptJob => "kept_job",
        }
    }
}

#[derive(Clone)]
pub(super) struct Hold {
    pub ticket: TicketId,
    pub rule: Rule,
    pub until: Duration,
    pub retry: u64,
}

pub(super) struct LoggedHold {
    began: Duration,
    until: Duration,
}

pub(super) struct Decision {
    pub why: HeldBack,
    pub holds: Vec<Hold>,
}

impl Taken {
    pub(super) fn held_decision(&self, cap: u32, need: &Need) -> Option<Decision> {
        let why = self.held(cap, need)?;
        let mut holds = Vec::new();
        if matches!(why, HeldBack::Queued { .. })
            && let Some((ticket, _)) = self.kept_from(need)
        {
            holds.push(Hold {
                ticket,
                rule: Rule::KeptJob,
                until: Duration::MAX,
                retry: 0,
            });
        }
        Some(Decision { why, holds })
    }

    /// Once a wake's 15 seconds end, no further hold in its retry interval.
    pub(super) fn protects(&self, ticket: Option<TicketId>, now: Duration) -> bool {
        let Some(ticket) = ticket else {
            return true;
        };
        match self.woken.get(&ticket) {
            Some(wake) if now < wake.until => true,
            Some(wake) if now < wake.again => false,
            _ => self
                .slot_wake
                .as_ref()
                .is_none_or(|wake| wake.slot_cooldown(ticket, now).is_none()),
        }
    }
}

impl BuildSlots {
    #[cfg(test)]
    pub(crate) fn hold_lines(&self) -> Vec<String> {
        self.hold_lines.lock().unwrap().clone()
    }

    pub(crate) fn waking(&self, wake: Arc<crate::dispatcher::Wake>) {
        if self.wake.set(wake.clone()).is_ok() {
            self.lock().slot_wake = Some(wake);
        }
    }

    /// Called with no slot lock held. The mailbox never locks dispatcher state.
    pub(super) fn wake_tickets(&self, tickets: Vec<TicketId>) {
        if let Some(wake) = self.wake.get() {
            for ticket in tickets {
                wake.slot(ticket);
            }
        }
    }

    pub(super) fn observe_holds(&self, taken: &mut Taken, holds: &[Hold]) -> Vec<TicketId> {
        let now = taken.monotonic();
        let mut wanted = Vec::new();
        taken
            .woken
            .retain(|_, wake| now < wake.again || now < wake.until);
        for hold in holds {
            if hold.rule != Rule::KeptJob {
                let fresh = taken
                    .woken
                    .get(&hold.ticket)
                    .is_none_or(|wake| now >= wake.again);
                if fresh {
                    // A short retry must not renew the same absent hold when
                    // its 15-second protection expires. Keep its allowance
                    // consumed until that absence's original deadline.
                    let retry = Duration::from_secs(hold.retry);
                    let again = if retry <= WOKEN_FOR {
                        (now + retry).max(hold.until)
                    } else {
                        now + retry
                    };
                    if let Some(wake) = &taken.slot_wake
                        && let Err(again) = wake.claim_slot(hold.ticket, now, again - now)
                    {
                        taken.woken.insert(hold.ticket, Woken { until: now, again });
                        continue;
                    }
                    taken.woken.insert(
                        hold.ticket,
                        Woken {
                            until: hold.until.min(now + WOKEN_FOR),
                            again,
                        },
                    );
                    wanted.push(hold.ticket);
                }
            }
            let id = (hold.ticket, hold.rule);
            if let std::collections::hash_map::Entry::Vacant(entry) = taken.hold_logs.entry(id) {
                let until = if hold.rule == Rule::KeptJob {
                    hold.until
                } else {
                    taken.woken[&hold.ticket].until
                };
                entry.insert(LoggedHold { began: now, until });
                self.hold_log("hold_start", hold.ticket, hold.rule, None);
            }
        }
        self.end_holds(taken);
        wanted
    }

    /// End records at the next observation of a grant, expiry or withdrawal,
    /// using the deadline (not the observation time) for an expired hold.
    pub(super) fn end_holds(&self, taken: &mut Taken) {
        let now = taken.monotonic();
        let ends: Vec<_> = taken
            .hold_logs
            .iter()
            .filter_map(|(&(ticket, rule), logged)| {
                let until = match rule {
                    Rule::AbsentCheck => taken.absent_until(ticket, self.cap()),
                    Rule::Seeker => taken.seeker_until(ticket, self.cap()),
                    Rule::KeptJob => taken
                        .kept
                        .as_ref()
                        .filter(|kept| kept.ticket == ticket)
                        .map(|kept| kept.job.as_ref().map_or(Duration::MAX, |(_, until)| *until)),
                };
                let until = if rule == Rule::KeptJob {
                    until
                } else {
                    until.map(|until| {
                        taken
                            .woken
                            .get(&ticket)
                            .map_or(until, |wake| until.min(wake.until))
                    })
                };
                let full = taken.keys.len() >= self.cap() as usize;
                match until {
                    Some(until) if until > now && !full => None,
                    _ => Some((
                        (ticket, rule),
                        until
                            .unwrap_or(now)
                            .min(logged.until)
                            .min(now)
                            .saturating_sub(logged.began),
                    )),
                }
            })
            .collect();
        for ((ticket, rule), elapsed) in ends {
            taken.hold_logs.remove(&(ticket, rule));
            self.hold_log("hold_end", ticket, rule, Some(elapsed));
        }
    }

    fn hold_log(&self, action: &str, ticket: TicketId, rule: Rule, elapsed: Option<Duration>) {
        if let Some(host) = self.host.get() {
            let line = hold_line(action, host, ticket, rule, elapsed);
            eprintln!("{line}");
            #[cfg(test)]
            self.hold_lines.lock().unwrap().push(line);
        }
    }
}

fn hold_line(
    action: &str,
    host: &str,
    ticket: TicketId,
    rule: Rule,
    elapsed: Option<Duration>,
) -> String {
    let mut line = format!(
        "yardd: build slot {action} host={host} ticket={ticket} rule={}",
        rule.name()
    );
    if let Some(elapsed) = elapsed {
        line.push_str(&format!(" held_ms={}", elapsed.as_millis()));
    }
    line
}
