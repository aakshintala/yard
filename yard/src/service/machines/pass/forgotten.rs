//! Machines nobody remembers, and machines that are gone (machines.md section 4,
//! "A machine nobody remembers", and "Leaving").
//!
//! Edit it for: what yard does with a machine it finds at a service with no
//! record, one whose host left the config, one long unused, or one that
//! vanished. What a remembered machine's state calls for is in `pass.rs`.

use super::*;

impl Pass<'_> {
    /// Look for machines yard has forgotten at one service (machines.md
    /// section 4, "A machine nobody remembers", point 4), under the label of
    /// every host yard rents or ever rented there. `true` once every one found
    /// is stopped; else the caller looks again soon.
    pub(crate) fn find_forgotten(&self, service: &str) -> Result<bool, PassError> {
        let Some(rental) = (self.rental)(service) else {
            return Ok(true);
        };
        let mut labels: std::collections::BTreeSet<(String, String)> = self
            .store
            .machine_labels()?
            .into_iter()
            .filter(|(at, _, _)| at == service)
            .map(|(_, host, label)| (host, label))
            .collect();
        for (host, wanted) in &self.config.hosts {
            if wanted.rented.as_ref().is_some_and(|r| r.rental == service) {
                labels.insert((host.clone(), format!("yard-{host}")));
            }
        }
        let mut settled = true;
        for (host, label) in labels {
            settled &= match rental.find(&label) {
                Ok(found) => self.keep_one(rental.as_ref(), service, &host, &label, found)?,
                Err(_) => false,
            };
        }
        Ok(settled)
    }

    /// Of the machines under one label keep the recorded one, else the older,
    /// and stop the others. Yard deletes none of them.
    pub(super) fn keep_one(
        &self,
        rental: &dyn Rental,
        service: &str,
        host: &str,
        label: &str,
        mut found: Vec<Machine>,
    ) -> Result<bool, PassError> {
        found.retain(|machine| machine.state != State::Deleting);
        found.sort_by_key(|m| (m.created.is_none(), m.created.clone(), m.id.clone()));
        let Some(older) = found.first() else {
            return Ok(true);
        };
        let live = self.store.live_rented_machine(host)?;
        // The host's record may be of a machine at another service.
        let live_here = live.as_ref().filter(|live| live.service == service);
        let recorded = live_here.and_then(|live| live.service_id.clone());
        let keep = recorded.unwrap_or_else(|| older.id.clone());
        if live.is_none() {
            // Terms of zero: nobody said yes to spending anything on it.
            self.store.create_rented_machine(&RentedMachine {
                id: 0,
                host: host.into(),
                service: service.into(),
                service_id: Some(keep.clone()),
                label: label.into(),
                wanted: ASLEEP.into(),
                why: NO_RECORD.into(),
                setup_step: None,
                leaving_step: None,
                question: "none".into(),
                size: older.size.clone().unwrap_or_else(|| "unknown".into()),
                hourly_price: 0.0,
                storage_price: 0.0,
                plan: String::new(),
                monthly_limit: 0.0,
                gone: false,
            })?;
        }
        let mut settled = true;
        let kept_here = live.is_none() || live_here.is_some();
        for extra in found.iter().filter(|m| !kept_here || m.id != keep) {
            self.tell(
                host,
                &format!("extra {}", extra.id),
                format!(
                    "{service} has another machine for {}: {}",
                    shown_host(host),
                    extra.id
                ),
                "Yard keeps the one it has on record, or the older, and stops this one.",
                "Delete it at the service if you do not need its disk.",
            )?;
            if extra.state != State::Stopped {
                // Stopping twice is harmless and this machine has no row, so
                // the send is not recorded: the next look reads it again.
                settled = false;
                if let Err(failure) = rental.stop(&extra.id) {
                    eprintln!("yardd: stopping {}: {}", extra.id, said(&failure));
                }
            }
        }
        Ok(settled)
    }
}

impl Look<'_> {
    /// The machine vanished: "Leaving", steps 1 to 3 (machines.md section 2).
    /// Each is recorded before it is done, so a restart goes on from it.
    pub(super) fn leave(&mut self) -> Result<(), PassError> {
        let Pass { store, shared, .. } = *self.pass;
        let host = self.row.host.clone();
        let from = self.row.leaving_step.clone();
        let from = from.and_then(|step| LEAVING.iter().position(|name| *name == step));
        for step in &LEAVING[from.unwrap_or(0)..] {
            self.put_row(|row| row.leaving_step = Some(step.to_string()))?;
            match *step {
                "tickets" => {
                    let seen = format!("{host}'s machine is gone, and its worktree with it");
                    hosts::park_lost(store, &host, &seen)?;
                    hosts::end_lost_jobs(store, shared, &host, &seen)?;
                }
                "token" => {
                    let worker = format!("worker:{host}");
                    shared
                        .workers
                        .revoking(|| store.revoke_tokens(&Revoke::Identity(&worker), "yardd"))?;
                }
                _ => {
                    if !self.off_network() {
                        return Ok(());
                    }
                }
            }
        }
        if let Some((run, _)) = store.open_machine_run(self.row.id)? {
            store.end_machine_run(run, self.pass.now)?;
        }
        store.end_alerts(&hosts::down_key(&host), "Its machine is gone.")?;
        self.tell(
            "gone",
            format!(
                "{}'s machine is gone from {}",
                shown_host(&host),
                self.row.service
            ),
            "Its tickets are parked; work there that was not pushed is lost.",
            "Rent it again if you still want it.",
        )?;
        self.put_row(|row| {
            row.leaving_step = None;
            row.gone = true;
        })
    }

    /// Whether the machine is off the private network; what fails is tried
    /// again at the next look.
    pub(super) fn off_network(&self) -> bool {
        let host = &self.row.host;
        let Some(network) = &self.pass.network else {
            eprintln!("yardd: {host} can't leave the private network: none is set up");
            return false;
        };
        let removed = network.find(host).and_then(|devices| {
            devices
                .iter()
                .try_for_each(|device| match network.remove(&device.id) {
                    Err(Failure::Gone) => Ok(()),
                    removed => removed,
                })
        });
        if let Err(failure) = &removed {
            eprintln!(
                "yardd: taking {host} off the private network: {}",
                said(failure)
            );
        }
        removed.is_ok()
    }

    /// A machine whose host left the config is stopped, and so was one found
    /// with no record; the person is asked once whether to delete it.
    pub(super) fn forgotten(&mut self) -> Result<(), PassError> {
        if self.row.wanted == DELETED {
            return Ok(());
        }
        let in_config = self.pass.rented_in_config(&self.row.host);
        if in_config && self.row.why != NO_RECORD {
            self.watch.asked_left = None;
            return Ok(());
        }
        if !in_config && self.wanted_up() && self.row.why != KEEP_DISK {
            // Setup ends with it: nothing is left to set up for.
            self.put_row(|row| row.setup_step = None)?;
            self.want(ASLEEP, "its host is not in the config".into())?;
        }
        if self.watch.asked_left.is_none() {
            let why = match in_config {
                true => "Yard had no record of this machine, so it stops it.",
                false => "No host in the config uses this machine, so yard stops it.",
            };
            if self.ask_to_delete(why.into())? {
                self.watch.asked_left = Some(self.pass.now);
            }
        }
        Ok(())
    }

    /// No ticket for 30 days: ask once whether to delete it, and again only
    /// after a ticket has used it since.
    pub(super) fn unused(&mut self) -> Result<(), PassError> {
        let store = self.pass.store;
        let Some(last) = store.machine_last_used(self.row.id)? else {
            return Ok(());
        };
        let asked = self.watch.asked_unused.is_some_and(|at| at > last);
        if asked || self.watch.asked_left.is_some() || self.pass.now - last < UNUSED_DAYS * DAY {
            return Ok(());
        }
        let why = format!(
            "No ticket has used it for {UNUSED_DAYS} days. Keeping it asleep costs {} a month{}.",
            dollars(self.row.storage_price),
            match self.row.plan.is_empty() {
                true => String::new(),
                false => format!(", with the plan at {}", self.row.plan),
            }
        );
        if self.ask_to_delete(why)? {
            self.watch.asked_unused = Some(self.pass.now);
        }
        Ok(())
    }

    /// `true` once a question on deleting the machine is open.
    pub(super) fn ask_to_delete(&self, why: String) -> Result<bool, PassError> {
        let host = &self.row.host;
        if let Err(error) = self.pass.asks().ask_to_delete(host, vec![why]) {
            eprintln!("yardd: asking whether to delete {host}: {error}");
        }
        let open = self.pass.store.open_machine_ask(KeepItem::Deletion, host)?;
        Ok(open.is_some())
    }
}
