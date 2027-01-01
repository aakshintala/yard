//! How a machine leaves (machines.md section 2, "Leaving"): its tickets park,
//! its token and its place on the private network go, and the service deletes
//! it. A machine that vanished takes the first three steps.
//!
//! Edit it for: what each leaving step does, how it goes on after a restart,
//! and what the person is told when one can't finish. What decides that a
//! machine vanished is in `pass.rs`; the yes to delete one is asked for in
//! `machines/asks.rs`.

use super::*;
use crate::service::tokens::rented_identity;

const TICKETS: &str = "tickets";
const TOKEN: &str = "token";
const NETWORK: &str = "network";
const DELETE: &str = "delete";
/// The `leaving_step` values, in order.
const LEAVING: [&str; 4] = [TICKETS, TOKEN, NETWORK, DELETE];

/// What the pass may have open about a machine, by the key [`Pass::tell`] takes.
const TOLD: [&str; 12] = [
    "start", "stop", "unasked", "disk", "price", "service", "limit", "cost", NETWORK, DELETE,
    "setup", "signin",
];

impl Pass<'_> {
    /// Take a machine as far through its leaving as it goes now. Each step is
    /// recorded before it is done, so a restart goes on from it, and access is
    /// cut without asking the rental service anything.
    pub(super) fn leave(
        &self,
        mut row: RentedMachine,
        mut watch: MachineWatch,
    ) -> Result<(), PassError> {
        let from = row.leaving_step.clone();
        let from = from.and_then(|step| LEAVING.iter().position(|name| *name == step));
        for step in &LEAVING[from.unwrap_or(0)..] {
            // A machine that vanished has nothing left to delete.
            if *step == DELETE && row.wanted != DELETED {
                break;
            }
            self.put_row(&mut row, |row| row.leaving_step = Some(step.to_string()))?;
            match *step {
                TICKETS => self.park_work(&row)?,
                TOKEN => {
                    let worker = rented_identity(&row.host);
                    let revoke = Revoke::Identity(&worker);
                    self.shared
                        .workers
                        .revoking(|| self.store.revoke_tokens(&revoke, "yardd"))?;
                    // A ticket placed between step 1 and here was started by a
                    // worker that is cut off now: no other can follow it.
                    self.park_work(&row)?;
                }
                NETWORK => {
                    if !self.off_network(&row)? {
                        return self.network_waits(&row, watch);
                    }
                    self.end_told(&row.host, &[NETWORK], "It is off the private network.")?;
                    watch.leave_waits_since = None;
                    self.store.put_machine_watch(row.id, &watch)?;
                }
                _ => return self.delete(row, watch),
            }
        }
        self.left(row)
    }

    /// Step 1: nothing runs there any more, and its tickets park.
    fn park_work(&self, row: &RentedMachine) -> Result<(), PassError> {
        let (store, host) = (self.store, &row.host);
        let deleting = row.wanted == DELETED;
        let seen = match deleting {
            true => format!("{host}'s machine is being deleted, and its worktree with it"),
            false => format!("{host}'s machine is gone, and its worktree with it"),
        };
        hosts::park_lost(store, host, &seen)?;
        hosts::end_lost_jobs(store, self.shared, host, &seen)?;
        hosts::end_jobs_there(store, self.shared, host, &seen)?;
        // Told here: the steps below may wait on the network.
        store.end_alerts(&hosts::down_key(host), "Its machine is gone.")?;
        if !deleting {
            self.tell(
                host,
                "gone",
                format!(
                    "{}'s machine is gone from {}",
                    shown_host(host),
                    row.service
                ),
                "Its tickets are parked; work there that was not pushed is lost.",
                "Rent it again if you still want it.",
            )?;
        }
        Ok(())
    }

    /// Step 3: whether the machine is off the private network. It joined under
    /// its label. What fails is tried again at the next look.
    fn off_network(&self, row: &RentedMachine) -> Result<bool, PassError> {
        let (host, label) = (&row.host, &row.label);
        // A second machine found under the label never joined: the entry is
        // the host's own machine's, which stays.
        let rows = self.store.live_rented_machines()?;
        if rows
            .iter()
            .any(|other| other.id != row.id && format!("yard-{}", other.host) == *label)
        {
            return Ok(true);
        }
        let Some(network) = &self.network else {
            eprintln!("yardd: {host} can't leave the private network: none is set up");
            return Ok(false);
        };
        let removed = network.find(label).and_then(|devices| {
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
        Ok(removed.is_ok())
    }

    fn network_waits(&self, row: &RentedMachine, mut watch: MachineWatch) -> Result<(), PassError> {
        let since = *watch.leave_waits_since.get_or_insert(self.now);
        self.store.put_machine_watch(row.id, &watch)?;
        if self.now - since >= TEN_MINUTES {
            let host = shown_host(&row.host);
            self.tell(
                &row.host,
                NETWORK,
                format!("Yard can't take {host} off the private network"),
                "Its worker token is revoked, but its machine is not deleted before this is done.",
                "Check the key in `[network]`; yard tries again by itself.",
            )?;
        }
        Ok(())
    }

    /// Step 4: the service deletes the machine, and only a read that finds it
    /// gone ends it.
    fn delete(&self, row: RentedMachine, watch: MachineWatch) -> Result<(), PassError> {
        let Some(rental) = (self.rental)(&row.service) else {
            let why = format!("{} is not set up.", row.service);
            return self.delete_by_hand(&row, &why);
        };
        let mut look = Look {
            pass: self,
            rental,
            id: row.service_id.clone().unwrap_or_default(),
            row,
            watch,
        };
        let since = *look.watch.leave_waits_since.get_or_insert(self.now);
        look.save()?;
        let done = match look.row.service_id {
            None => look.adopt()?,
            Some(_) => false,
        };
        if done || (look.row.service_id.is_some() && look.deleted()?) {
            return self.left(look.row);
        }
        if self.now - since >= TEN_MINUTES {
            self.delete_by_hand(&look.row, "It has not finished in ten minutes.")?;
        }
        Ok(())
    }

    fn delete_by_hand(&self, row: &RentedMachine, why: &str) -> Result<(), PassError> {
        let (host, service) = (shown_host(&row.host), &row.service);
        let machine = match &row.service_id {
            Some(id) => format!("machine {id}"),
            None => format!("any machine labelled {}", row.label),
        };
        Ok(self.tell(
            &row.host,
            DELETE,
            format!("{service} has not deleted {host}'s machine"),
            &format!("{why} It can't reach yard any more, but it may still cost money."),
            &format!(
                "Delete {machine} on {service}'s own page. Yard closes this once it reads that \
                 the machine is gone."
            ),
        )?)
    }

    /// Nothing of the machine is left.
    fn left(&self, mut row: RentedMachine) -> Result<(), PassError> {
        if let Some((run, _)) = self.store.open_machine_run(row.id)? {
            self.store.end_machine_run(run, self.now)?;
        }
        self.end_told(&row.host, &TOLD, "Its machine is gone.")?;
        self.put_row(&mut row, |row| {
            row.leaving_step = None;
            row.gone = true;
        })
    }
}

impl Look<'_> {
    /// Find the machine a `make` may have left under the label, when its id
    /// was never recorded. `true` when there is none.
    fn adopt(&mut self) -> Result<bool, PassError> {
        let store = self.pass.store;
        let Ok(mut found) = self.rental.find(&self.row.label) else {
            return Ok(false);
        };
        // A second machine under the label has a row and a question of its own.
        let rows = store.live_rented_machines()?;
        found.retain(|machine| {
            !rows.iter().any(|row| {
                row.service == self.row.service && row.service_id.as_ref() == Some(&machine.id)
            })
        });
        found.sort_by_key(|m| (m.created.is_none(), m.created.clone(), m.id.clone()));
        if let Some(machine) = found.into_iter().next() {
            self.id = machine.id.clone();
            self.put_row(|row| row.service_id = Some(machine.id))?;
            return Ok(false);
        }
        // A `make` just sent may not show yet.
        let making = store
            .open_machine_op(self.row.id)?
            .is_some_and(|op| self.pass.now - op.sent_at < TEN_MINUTES);
        if !making {
            self.settle(&Err(Failure::Gone))?;
        }
        Ok(!making)
    }

    /// Read the machine, and have it deleted unless that is under way. `true`
    /// once a read finds it gone.
    fn deleted(&mut self) -> Result<bool, PassError> {
        let read = self.rental.read(&self.id);
        self.settle(&read)?;
        let state = match read {
            Err(Failure::Gone) => return Ok(true),
            // Nothing is sent to a machine whose state is not known.
            Err(_) => return Ok(false),
            Ok(machine) => machine.state,
        };
        if state == State::Deleting || self.waiting() {
            return Ok(false);
        }
        let op = self.begin(DELETE)?;
        let answer = self.rental.delete(&self.id, &self.id);
        self.answered(op, &answer)?;
        match &answer {
            // The service may take a while to say `deleting`.
            Ok(_) => self.watch.retry_at = Some(self.pass.now + TEN_MINUTES),
            Err(Failure::Refused(why)) => {
                self.watch.retry_at = Some(self.pass.now + HOUR);
                self.pass
                    .delete_by_hand(&self.row, &format!("It refused: {why}."))?;
            }
            Err(_) => {}
        }
        self.save()?;
        Ok(false)
    }
}
