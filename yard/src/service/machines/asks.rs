//! `yard host rent`, `sleep`, `delete` and `list` (machines.md section 5).
//!
//! Edit it for: what each command checks before it asks the owner, and what
//! it prints. The questions' words and the record of a yes are in the store's
//! `machine_asks.rs`; whether a yes is needed is `machines::new_yes`. Nothing
//! here makes, starts, stops or deletes a machine.

use std::sync::Arc;

use crate::cli::{CliError, HostCommand, Output};
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::config::shown_host;
use crate::ports::git::WorktreeState;
use crate::ports::rental::{Failure, Rental};
use crate::store::machine_asks::{ASLEEP, DELETED, DeleteAsk, RentAsk, UP, dollars};
use crate::store::machines::{RentedMachine, utc_date};
use crate::store::{KeepItem, NewPost, OWNER, PostKind, Store, StoreError, WIP_FAILED, WIP_SAVED};
use crate::types::TicketId;

use super::cost::{self, Money};
use super::pass::idle::start_was_refused;
use super::setup::setup_stopped;
use super::{Change, NewYes, Request, new_yes};

/// Why a machine sleeps once the jobs on it have ended, as `yard host sleep`
/// without `--now` asks.
pub(super) const SLEEP_WHEN_DONE: &str = "yard host sleep";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What the commands read, so tests can pass fakes.
pub(crate) struct Asks<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    /// The rental service configured under a name.
    pub rental: &'a dyn Fn(&str) -> Option<Arc<dyn Rental>>,
    /// A ticket's worktree as it is now, on whichever host holds it.
    pub worktree: &'a dyn Fn(TicketId) -> Result<Option<WorktreeState>, ConductorError>,
    pub now: i64,
}

fn refuse<T>(why: String) -> Result<T, CliError> {
    Err(CliError::Service(why))
}

fn output(value: serde_json::Value, text: String) -> Output {
    Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

/// A price the service stated, or why it can't be used. An absent price is
/// never read as zero.
fn stated(price: Option<f64>, what: &str) -> Result<f64, CliError> {
    match price {
        Some(price) if price.is_finite() && price >= 0.0 => Ok(price),
        _ => refuse(format!(
            "can't read {what} from the service, so nothing was asked"
        )),
    }
}

/// The dollars a plan's words state, as in `$20 a month`.
fn plan_price(plan: &str) -> Option<f64> {
    let (_, rest) = plan.split_once('$')?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(rest.len());
    rest[..end]
        .replace(',', "")
        .trim_end_matches('.')
        .parse()
        .ok()
}

fn compare(old: Option<f64>, new: Option<f64>) -> Change {
    match (old, new) {
        (Some(old), Some(new)) if new < old => Change::Smaller,
        (Some(_), Some(_)) => Change::Bigger,
        _ => Change::Unknown,
    }
}

impl Asks<'_> {
    pub(crate) fn run(&self, command: &HostCommand) -> Result<Output, CliError> {
        match command {
            HostCommand::Rent { host } => self.rent(host, None),
            HostCommand::Sleep { host, now } => self.sleep(host, *now),
            HostCommand::Delete { host } => self.delete(host),
            HostCommand::List => self.list(),
            _ => refuse("this is not a rented host command".into()),
        }
    }

    /// Ask for a yes to renting `host`'s machine. `billed` is what an hour of
    /// the one it has costs, when that is above its size's price.
    pub(super) fn rent(&self, host: &str, billed: Option<f64>) -> Result<Output, CliError> {
        let shown = shown_host(host);
        let Some(wanted) = self.config.hosts.get(host).and_then(|h| h.rented.as_ref()) else {
            return refuse(format!(
                "{shown} has no `[hosts.{shown}.rented]` in the config"
            ));
        };
        let live = self.store.live_rented_machine(host)?;
        if let Some(live) = &live {
            if live.wanted == DELETED {
                return refuse(format!(
                    "{shown} is being deleted; rent it again once it is gone"
                ));
            }
            if live.service != wanted.rental {
                return refuse(format!(
                    "{shown} is still rented from {}; delete it before you rent it from {}",
                    live.service, wanted.rental
                ));
            }
        }
        if let Some(open) = self.store.open_machine_ask(KeepItem::Spend, host)? {
            return refuse(already_asked(open));
        }
        let Some(rental) = (self.rental)(&wanted.rental) else {
            return refuse(format!("rental service {} is not set up", wanted.rental));
        };
        let price = rental.price_details(&wanted.size).map_err(|failure| {
            CliError::Service(format!(
                "can't read the price from {}, so nothing was asked: {}",
                wanted.rental,
                match failure {
                    Failure::Refused(why) => why,
                    Failure::Busy(_) => "it is busy".into(),
                    Failure::Gone => "it does not know that size".into(),
                    Failure::NoAnswer => "it gave no answer".into(),
                }
            ))
        })?;
        let hourly_price = stated(price.hourly, "the hourly price")?;
        let hourly_price = billed.map_or(hourly_price, |billed| billed.max(hourly_price));
        let storage_price = stated(price.stopped_monthly, "the price of a stopped machine")?;
        let plan = price.plan.unwrap_or_default();
        let monthly_limit = wanted.monthly_limit_usd.0;
        if !plan.is_empty() {
            let costs = stated(plan_price(&plan), "the plan's price")?;
            if monthly_limit < costs {
                return refuse(format!(
                    "the limit of {} a month is below the {} the plan costs, so nothing was asked",
                    dollars(monthly_limit),
                    dollars(costs)
                ));
            }
        }
        let request = match &live {
            None => Request::AnotherMachine,
            Some(live) => {
                let sizes = rental.facts().sizes;
                let scale = |size: &str| sizes.iter().find(|(name, _)| name == size)?.1;
                Request::Terms {
                    size: match live.size == wanted.size {
                        true => Change::Same,
                        false => compare(scale(&live.size), scale(&wanted.size)),
                    },
                    plan: match live.plan == plan {
                        true => Change::Same,
                        false if plan.is_empty() => Change::Smaller,
                        false if live.plan.is_empty() => Change::Bigger,
                        false => compare(plan_price(&live.plan), plan_price(&plan)),
                    },
                    old_hourly: live.hourly_price,
                    new_hourly: hourly_price,
                    old_storage: live.storage_price,
                    new_storage: storage_price,
                    old_limit: live.monthly_limit,
                    new_limit: monthly_limit,
                }
            }
        };
        if let Some(live) = &live
            && new_yes(request) != Some(NewYes::Spend)
        {
            if self.set_up_again(host)? {
                return Ok(output(
                    serde_json::json!({"host": host, "question": null, "covered_by": live.question, "resumed": true}),
                    format!(
                        "{shown}: its setup goes on, under the owner's yes to {}",
                        live.question
                    ),
                ));
            }
            return Ok(output(
                serde_json::json!({"host": host, "question": null, "covered_by": live.question}),
                format!(
                    "{shown}: the owner's yes to {} already covers this, so nothing was asked",
                    live.question
                ),
            ));
        }
        let ask = RentAsk {
            host: host.into(),
            service: wanted.rental.clone(),
            size: wanted.size.clone(),
            hourly_price,
            storage_price,
            plan,
            monthly_limit,
        };
        self.file(KeepItem::Spend, host, ask.question())
    }

    /// File one question, unless one about this host is open.
    fn file(&self, item: KeepItem, host: &str, body: String) -> Result<Output, CliError> {
        let matches = match item {
            KeepItem::Spend => RentAsk::from_body(&body).is_some_and(|ask| ask.host == host),
            KeepItem::Deletion => DeleteAsk::from_body(&body).is_some_and(|ask| ask.host == host),
            _ => false,
        };
        if !matches {
            return refuse("machine question does not match the host asked about".into());
        }
        let Some(chief) = self.config.chief() else {
            return refuse("no role has `chief = true`, so no role can ask the owner".into());
        };
        let id = self.store.joined(|| -> Result<i64, CliError> {
            if let Some(open) = self.store.open_machine_ask(item, host)? {
                return refuse(already_asked(open));
            }
            Ok(self
                .store
                .new_post(&NewPost {
                    sender: chief.into(),
                    addressee: Some(OWNER.into()),
                    kind: PostKind::Question,
                    ticket: None,
                    reply_to: None,
                    body,
                })?
                .id)
        })?;
        Ok(output(
            serde_json::json!({"host": host, "question": id}),
            format!("{}: asked the owner in P-{id}", shown_host(host)),
        ))
    }

    /// The machine a command is about: one that is rented and staying.
    fn staying(&self, host: &str) -> Result<RentedMachine, CliError> {
        let shown = shown_host(host);
        match self.store.live_rented_machine(host)? {
            Some(machine) if machine.wanted == DELETED => {
                refuse(format!("{shown} is already being deleted"))
            }
            Some(machine) => Ok(machine),
            None => refuse(format!("{shown} is not rented")),
        }
    }

    /// Go on with a setup that stopped, or with one whose start was refused.
    /// The row is read and written in one transaction.
    fn set_up_again(&self, host: &str) -> Result<bool, CliError> {
        self.store.joined(|| {
            let Some(mut machine) = self.store.live_rented_machine(host)? else {
                return Ok(false);
            };
            let unfinished = machine.setup_step.is_some()
                || machine.service_id.is_none()
                || setup_stopped(&machine.why);
            if machine.wanted != ASLEEP || machine.leaving_step.is_some() || !unfinished {
                return Ok(false);
            }
            machine.wanted = UP.into();
            machine.why = "yard host rent".into();
            self.store.update_rented_machine(&machine)?;
            Ok(true)
        })
    }

    /// Want `host` asleep. The row is read and written in one transaction, so
    /// the pass and this never write over each other. One already going to
    /// sleep keeps its reason, but `now` ends a wait for its jobs, and a
    /// person's word lets yard ask again after a refused start.
    fn sleep(&self, host: &str, now: bool) -> Result<Output, CliError> {
        let shown = shown_host(host);
        let changed = self.store.joined(|| -> Result<bool, CliError> {
            let mut machine = self.staying(host)?;
            if machine.leaving_step.is_some() {
                return refuse(format!("{shown} is leaving yard"));
            }
            if machine.setup_step.is_some() || machine.service_id.is_none() {
                return refuse(format!("{shown} is still being set up"));
            }
            let replaces = machine.wanted != ASLEEP
                || (now && machine.why == SLEEP_WHEN_DONE)
                || start_was_refused(&machine.why)
                || setup_stopped(&machine.why);
            if replaces {
                machine.wanted = ASLEEP.into();
                machine.why = match now {
                    true => "yard host sleep --now",
                    false => SLEEP_WHEN_DONE,
                }
                .into();
                self.store.update_rented_machine(&machine)?;
            }
            Ok(replaces)
        })?;
        Ok(output(
            serde_json::json!({"host": host, "wanted": ASLEEP, "now": now, "changed": changed}),
            match (changed, now) {
                (false, _) => format!("{shown}: already wanted asleep"),
                (true, true) => format!("{shown}: wanted asleep, ending its jobs"),
                (true, false) => format!("{shown}: wanted asleep, once its jobs end"),
            },
        ))
    }

    fn delete(&self, host: &str) -> Result<Output, CliError> {
        self.ask_to_delete(host, Vec::new())
    }

    /// Ask whether to delete `host`'s machine: `why` yard asks unprompted,
    /// then what deleting it loses.
    pub(super) fn ask_to_delete(&self, host: &str, why: Vec<String>) -> Result<Output, CliError> {
        let machine = self.staying(host)?;
        if let Some(open) = self.store.open_machine_ask(KeepItem::Deletion, host)? {
            return refuse(already_asked(open));
        }
        let connected = self.store.host_connected(host)?;
        let tickets = crate::service::hosts::placed_on(self.store, host)?;
        let mut lost = why;
        if tickets.is_empty() {
            lost.push("No open ticket is placed there.".into());
        }
        for ticket in tickets {
            lost.push(self.lost_with(ticket, connected)?);
        }
        let ask = DeleteAsk {
            host: host.into(),
            machine: machine.id,
            service: machine.service,
            size: machine.size,
            lost,
        };
        self.file(KeepItem::Deletion, host, ask.question())
    }

    /// One line on `ticket`'s work that deleting its machine would lose: read
    /// now when the machine answers, else from what yard last knew.
    fn lost_with(&self, ticket: TicketId, connected: bool) -> Result<String, StoreError> {
        let events = self
            .store
            .newest_named(ticket, &[WIP_SAVED, WIP_FAILED], i64::MAX)?;
        let last = |name: &str| events.iter().find(|event| event.name == name);
        let (saved, failed) = (last(WIP_SAVED), last(WIP_FAILED));
        let save_failed = match (saved, failed) {
            (Some(saved), Some(failed)) => failed.seq > saved.seq,
            (saved, failed) => saved.is_none() && failed.is_some(),
        };
        let kept = saved.is_some_and(|event| event.payload["kept"] == true);
        let commit = saved.and_then(|event| event.payload["commit"].as_str());
        let pushed = crate::store::event_read::lenient_facts(self.store, ticket)?
            .pushed
            .map(|sha| sha.to_string());
        if connected && let Ok(Some(now)) = (self.worktree)(ticket) {
            let head = now.head.to_string();
            let safe =
                pushed.as_deref() == Some(&*head) || (!kept && commit == Some(head.as_str()));
            let commits = match safe {
                true => format!("its commit {head} is pushed"),
                false => format!("commit {head} is not pushed"),
            };
            return Ok(match now.uncommitted.len() {
                0 => format!("{ticket}: {commits}."),
                files => format!("{ticket}: {commits}, and {files} changed files are uncommitted."),
            });
        }
        let last = match (commit, pushed) {
            _ if save_failed => {
                "yard last failed to save its newest work, so commits there may not be pushed"
                    .to_string()
            }
            (Some(commit), _) if kept => {
                format!("commit {commit} was not pushed, and yard's own host keeps a copy")
            }
            (Some(commit), _) => format!("commit {commit} was pushed"),
            (None, Some(commit)) => format!("commit {commit} was pushed"),
            (None, None) => "yard knew of no pushed commit".to_string(),
        };
        Ok(format!(
            "{ticket}: the machine can't be read now. From what yard last knew: {last}."
        ))
    }

    fn list(&self) -> Result<Output, CliError> {
        let live = self.store.live_rented_machines()?;
        let configured = self
            .config
            .hosts
            .iter()
            .filter(|(_, host)| host.rented.is_some())
            .map(|(name, _)| name.as_str());
        let hosts: std::collections::BTreeSet<&str> = configured
            .chain(live.iter().map(|machine| machine.host.as_str()))
            .collect();
        let mut rows = vec![
            [
                "HOST",
                "ID",
                "WANTED",
                "STATE",
                "REASON",
                "SPENT",
                "LIMIT",
                "DISK KEPT UNTIL",
            ]
            .map(String::from),
        ];
        for host in hosts {
            let configured = self
                .config
                .hosts
                .get(host)
                .and_then(|host| host.rented.as_ref())
                .map(|rented| rented.monthly_limit_usd.0);
            rows.push(match live.iter().find(|machine| machine.host == host) {
                Some(machine) => self.row(machine)?,
                None => [
                    shown_host(host).to_string(),
                    "-".into(),
                    "-".into(),
                    "not rented".into(),
                    "-".into(),
                    "$0.00".into(),
                    configured.map_or("-".into(), dollars),
                    "-".into(),
                ],
            });
        }
        let value = rows[1..]
            .iter()
            .map(|[host, id, wanted, state, reason, spent, limit, disk]| {
                serde_json::json!({"host": host, "id": id, "wanted": wanted, "state": state,
                    "reason": reason, "spent": spent, "limit": limit, "disk_kept_until": disk})
            })
            .collect::<Vec<_>>();
        let text = table(&rows);
        Ok(output(value.into(), text))
    }

    fn row(&self, machine: &RentedMachine) -> Result<[String; 8], CliError> {
        // A run that has not ended is clipped to `until`, one past now.
        let until = self.now + 1;
        let last = self
            .store
            .machine_runs_between(machine.id, 0, until)?
            .pop()
            .and_then(|run| run.ended_at);
        let running = last == Some(until);
        let state = if machine.wanted == DELETED {
            "leaving"
        } else if machine.service_id.is_none() {
            "not made"
        } else if !running {
            "stopped"
        } else if self.store.host_connected(&machine.host)? {
            "connected"
        } else {
            "up, not connected"
        };
        let disk = match last.filter(|_| !running) {
            Some(ended) => (self.rental)(&machine.service)
                .and_then(|rental| rental.facts().disk_retention_days)
                .and_then(|days| i64::try_from(days).ok())
                .map_or("unknown".into(), |days| {
                    utc_date(ended.saturating_add(days.saturating_mul(DAY_MS)))
                }),
            None => "-".into(),
        };
        let limit = cost::limit(self.config, machine);
        Ok([
            shown_host(&machine.host).to_string(),
            machine.service_id.clone().unwrap_or_else(|| "-".into()),
            machine.wanted.clone(),
            state.into(),
            machine.why.clone(),
            format!("${:.2}", self.spent(machine)?),
            dollars(limit),
            disk,
        ])
    }

    /// This UTC month's spend: the higher of yard's own count and the
    /// service's figure.
    fn spent(&self, machine: &RentedMachine) -> Result<f64, CliError> {
        if machine.service_id.is_none() {
            return Ok(0.0);
        }
        let watch = self.store.machine_watch(machine.id)?;
        let money = Money::of(self.store, self.config, machine, &watch, self.now)?;
        Ok(money.spent())
    }
}

fn already_asked(open: i64) -> String {
    format!("the owner already has this question open: P-{open}")
}

/// `rows` as text, each column as wide as its widest cell.
fn table<const N: usize>(rows: &[[String; N]]) -> String {
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max();
    let widths: Vec<usize> = (0..N).map(|column| width(column).unwrap_or(0)).collect();
    rows.iter()
        .map(|row| {
            row.iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:width$}"))
                .collect::<Vec<_>>()
                .join("  ")
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
