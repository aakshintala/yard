//! A rental service as the pass sees it: every call ends in bounded time.
//!
//! Edit it for: how long a look waits for a service, and what it reads when
//! the service hangs. The calls themselves are the adapter's (`ports/rental`).

use std::collections::BTreeSet;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::ports::rental::{
    CommandStatus, Facts, Failure, Input, Limits, Machine, Make, Price, Rental, Result, State,
};
use crate::service::daemon::named_thread;

/// Longer than an adapter's own limit on one request (70 seconds on boat.dev),
/// so this one ends only a call that hangs past it.
pub(super) const LIMIT: Duration = Duration::from_secs(90);

/// The looks, by name, whose call to a service is under way.
pub(super) type Calls = Arc<Mutex<BTreeSet<String>>>;

/// `rental` for the look named `look`. A call with no answer after `limit`
/// reads as [`Failure::NoAnswer`]: it may still take effect. Until it ends,
/// each later call of that look reads the same at once, so a hanging service
/// holds one thread for each look and never gets two calls at a time.
pub(super) struct Bounded {
    pub rental: Arc<dyn Rental>,
    pub look: String,
    pub calls: Calls,
    pub limit: Duration,
}

/// Takes a call off the ones under way however it ends.
struct Call(Calls, String);

impl Drop for Call {
    fn drop(&mut self) {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.remove(&self.1);
    }
}

impl Bounded {
    fn call<T: Send + 'static>(
        &self,
        run: impl FnOnce(&dyn Rental) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.call_for(self.limit, run)
    }

    fn call_for<T: Send + 'static>(
        &self,
        limit: Duration,
        run: impl FnOnce(&dyn Rental) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if !calls.insert(self.look.clone()) {
            return Err(Failure::NoAnswer);
        }
        drop(calls);
        let call = Call(self.calls.clone(), self.look.clone());
        let rental = self.rental.clone();
        let (answer, answered) = sync_channel(1);
        named_thread("machine-call", move || {
            let read = run(rental.as_ref());
            // Off first: the look's next call comes as soon as it has this one.
            drop(call);
            let _ = answer.send(read);
        });
        answered
            .recv_timeout(limit)
            .unwrap_or(Err(Failure::NoAnswer))
    }
}

impl Rental for Bounded {
    fn make(&self, request: &Make) -> Result<Machine> {
        let request = request.clone();
        self.call(move |rental| rental.make(&request))
    }
    fn find(&self, label: &str) -> Result<Vec<Machine>> {
        let label = label.to_string();
        self.call(move |rental| rental.find(&label))
    }
    fn read(&self, id: &str) -> Result<Machine> {
        let id = id.to_string();
        self.call(move |rental| rental.read(&id))
    }
    fn start(&self, id: &str, deadline: u64) -> Result<Machine> {
        let id = id.to_string();
        self.call(move |rental| rental.start(&id, deadline))
    }
    fn stop(&self, id: &str) -> Result<Machine> {
        let id = id.to_string();
        self.call(move |rental| rental.stop(&id))
    }
    fn delete(&self, id: &str, confirmation: &str) -> Result<State> {
        let (id, confirmation) = (id.to_string(), confirmation.to_string());
        self.call(move |rental| rental.delete(&id, &confirmation))
    }
    fn set_deadline(&self, id: &str, deadline: u64) -> Result<Machine> {
        let id = id.to_string();
        self.call(move |rental| rental.set_deadline(&id, deadline))
    }
    fn limits(&self) -> Result<Limits> {
        self.call(|rental| rental.limits())
    }
    fn cost(&self, id: &str, since: &str, until: &str) -> Result<Option<f64>> {
        let [id, since, until] = [id, since, until].map(String::from);
        self.call(move |rental| rental.cost(&id, &since, &until))
    }
    fn price(&self, size: &str) -> Result<Option<f64>> {
        let size = size.to_string();
        self.call(move |rental| rental.price(&size))
    }
    fn price_details(&self, size: &str) -> Result<Price> {
        let size = size.to_string();
        self.call(move |rental| rental.price_details(&size))
    }
    /// Fixed in the adapter: no service is asked.
    fn longest_deadline(&self) -> Result<Option<u64>> {
        self.call(|rental| rental.longest_deadline())
    }
    fn facts(&self) -> Facts {
        self.rental.facts()
    }
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: Input<'_>,
        timeout_seconds: u64,
    ) -> Result<CommandStatus> {
        let [id, command, user] = [id, command, user].map(String::from);
        let stdin = stdin.expose().to_vec();
        let limit = self.limit + Duration::from_secs(timeout_seconds);
        self.call_for(limit, move |rental| {
            let stdin = Input::from_bytes(&stdin);
            rental.run(&id, &command, &user, stdin, timeout_seconds)
        })
    }
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64> {
        let [id, command, user] = [id, command, user].map(String::from);
        self.call(move |rental| rental.start_command(&id, &command, &user))
    }
    fn command(&self, id: &str, process: u64) -> Result<CommandStatus> {
        let id = id.to_string();
        self.call(move |rental| rental.command(&id, process))
    }
    fn stop_command(&self, id: &str, process: u64) -> Result<()> {
        let id = id.to_string();
        self.call(move |rental| rental.stop_command(&id, process))
    }
    fn read_file(&self, id: &str, path: &str) -> Result<String> {
        let (id, path) = (id.to_string(), path.to_string());
        self.call(move |rental| rental.read_file(&id, &path))
    }
}
