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
    /// every host yard rents or ever rented there. `true` once every label was
    /// read; else the caller looks again soon.
    pub(crate) fn find_forgotten(&self, service: &str) -> Result<bool, PassError> {
        let Some(rental) = (self.rental)(service) else {
            return Ok(true);
        };
        let mut labels = std::collections::BTreeMap::<String, String>::new();
        let recorded = self.store.machine_labels()?.into_iter();
        let recorded = recorded.filter(|(at, _, _)| at == service);
        for (_, host, label) in recorded {
            // A second machine's row shares the label under a longer name
            // ([`extra_host`]): the label is the host's own.
            let of = labels.entry(label).or_insert_with(|| host.clone());
            if host.len() < of.len() {
                *of = host;
            }
        }
        for (host, wanted) in &self.config.hosts {
            if wanted.rented.as_ref().is_some_and(|r| r.rental == service) {
                labels.insert(format!("yard-{host}"), host.clone());
            }
        }
        let mut read = true;
        for (label, host) in labels {
            match rental.find(&label) {
                Ok(found) => self.record_found(service, &host, &label, found)?,
                Err(_) => read = false,
            }
        }
        Ok(read)
    }

    /// Record every machine under one label that has no row. The host keeps
    /// the recorded one, else the older; each other gets a row of its own. The
    /// looks at those rows stop the machines and ask about deleting them.
    fn record_found(
        &self,
        service: &str,
        host: &str,
        label: &str,
        mut found: Vec<Machine>,
    ) -> Result<(), PassError> {
        let rows = self.store.live_rented_machines()?;
        found.retain(|machine| {
            let id = Some(&machine.id);
            machine.state != State::Deleting
                && !rows
                    .iter()
                    .any(|row| row.service == service && row.service_id.as_ref() == id)
        });
        found.sort_by_key(|m| (m.created.is_none(), m.created.clone(), m.id.clone()));
        let mut found = found.into_iter();
        match rows.iter().find(|row| row.host == host) {
            None => {
                if let Some(older) = found.next() {
                    self.record(service, host.into(), label, older)?;
                }
            }
            // Its machine is being made: setup records the older.
            Some(row) if row.service == service && row.service_id.is_none() => {
                found.next();
            }
            Some(_) => {}
        }
        for extra in found {
            self.record(service, extra_host(host, &extra.id), label, extra)?;
        }
        Ok(())
    }

    fn record(
        &self,
        service: &str,
        host: String,
        label: &str,
        machine: Machine,
    ) -> Result<(), PassError> {
        // Terms of zero: nobody said yes to spending anything on it.
        self.store.create_rented_machine(&RentedMachine {
            id: 0,
            host,
            service: service.into(),
            service_id: Some(machine.id),
            label: label.into(),
            wanted: ASLEEP.into(),
            why: NO_RECORD.into(),
            setup_step: None,
            leaving_step: None,
            question: "none".into(),
            size: machine.size.unwrap_or_else(|| "unknown".into()),
            hourly_price: 0.0,
            storage_price: 0.0,
            plan: String::new(),
            monthly_limit: 0.0,
            gone: false,
        })?;
        Ok(())
    }
}

/// The name a second machine under `host`'s label is recorded and asked about
/// under. No host in the config has it, so no ticket runs there.
fn extra_host(host: &str, id: &str) -> String {
    format!("{host}-extra-{id}")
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
                    // Told here: the steps below may wait on the network.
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
            let why = match self.row.why == NO_RECORD {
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
