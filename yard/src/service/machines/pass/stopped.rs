//! Stopping a machine, and one that is stopped or failed (machines.md section
//! 3, "Asleep, waking or dead").
//!
//! Edit it for: how yard puts a machine to sleep, keeps a sleeping machine's
//! disk, and takes a stop it did not ask for or a failure. Starting a machine
//! and moving its deadline are in `pass.rs`.

use super::*;

impl Look<'_> {
    /// Wanted asleep and not there yet: send the first stop once its jobs have
    /// ended and its runner is ready for it.
    pub(super) fn go_to_sleep(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        if self.watch.settled || self.watch.stop_tries > 0 {
            return Ok(());
        }
        let host = &self.row.host;
        if self.row.why == SLEEP_WHEN_DONE
            && self.pass.connected(host)
            && !hosts::jobs_there(self.pass.store, host)?.is_empty()
        {
            // Not yet: the ten minutes count from the stop.
            self.watch.up_since = None;
            return self.keep_up(machine);
        }
        if self.jobs_stopped()? && self.prepared()? {
            self.stop()?;
        }
        Ok(())
    }

    /// Whether the machine may be stopped now its jobs have ended: its runner
    /// has stopped the build daemons and flushed the disk, or has had its two
    /// minutes. A runner that is away or refuses is asked again at each look
    /// until then.
    fn prepared(&mut self) -> Result<bool, PassError> {
        let now = self.pass.now;
        let since = *self.watch.preparing_since.get_or_insert(now);
        let left = since + PREPARE_LIMIT - now;
        if self.watch.prepared || left <= 0 {
            return Ok(true);
        }
        // Kept first: a restart goes on with the same two minutes.
        self.save()?;
        let host = &self.row.host;
        match (self.pass.prepare)(host, Duration::from_millis(left as u64)) {
            Ok(()) => self.watch.prepared = true,
            Err(error) => eprintln!("yardd: preparing {host} for its stop: {error}"),
        }
        self.save()?;
        Ok(self.watch.prepared)
    }

    pub(super) fn stop(&mut self) -> Result<(), PassError> {
        if self.waiting() {
            return Ok(());
        }
        // Kept first: a restart counts this try.
        self.watch.stop_sent_at = Some(self.pass.now);
        self.watch.stop_tries += 1;
        self.save()?;
        if let Err(Failure::Busy(_)) = self.send("stop", |rental, id| rental.stop(id))? {
            self.watch.stop_tries -= 1;
        }
        Ok(())
    }

    /// Ten minutes up unasked: stop it again, and tell the person when three
    /// stops did nothing. Its deadline is moved no more.
    pub(super) fn stop_again(&mut self) -> Result<(), PassError> {
        if self.watch.stop_tries == 0 && !self.watch.settled {
            return self.go_to_sleep(None);
        }
        if self.watch.stop_tries >= STOP_TRIES {
            let host = shown_host(&self.row.host);
            self.tell(
                "stop",
                format!(
                    "{host} will not stop: yard asked {} {STOP_TRIES} times",
                    self.row.service
                ),
                "It runs and costs money until its deadline.",
                "Stop it at the service.",
            )?;
        }
        if self.jobs_stopped()? && self.prepared()? {
            self.stop()?;
        }
        Ok(())
    }

    /// Asleep, as wanted. Wake it only when its disk would go.
    pub(super) fn asleep(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        let Pass { store, now, .. } = *self.pass;
        let host = self.row.host.clone();
        if !self.watch.settled || self.watch.down_since.is_some() {
            let text = format!("{} is asleep.", shown_host(&host));
            store.end_alerts(&hosts::down_key(&host), &text)?;
            self.pass.end_told(&host, &["stop", "service"], &text)?;
            hosts::end_jobs_there(store, self.pass.shared, &host, "its machine is asleep")?;
        }
        self.watch.settled = true;
        self.watch.stop_tries = 0;
        let sent = self.watch.stop_sent_at.take();
        let up_since = self.watch.up_since.take();
        self.watch.draining_since = None;
        self.watch.preparing_since = None;
        self.watch.prepared = false;
        self.watch.down_since = None;
        // Yard may see the stop days late, so its disk's days count from the
        // earliest it can have stopped: when yard sent the stop, else its
        // deadline, unless that is of an earlier start.
        let passed = self.watch.deadline.filter(|at| *at <= now);
        let passed = passed.filter(|at| up_since.is_none_or(|up| up < *at));
        let stopped = *self
            .watch
            .stopped_at
            .get_or_insert(sent.or(passed).unwrap_or(now));
        if self.row.why == PRICE_UP
            && self.watch.asked_price.is_none()
            && let Err(Unpriced::Higher(price)) = self.read_price(machine)
        {
            self.ask_price(price)?;
        }
        let Some(days) = self.rental.facts().disk_retention_days else {
            return Ok(());
        };
        let goes = stopped + days as i64 * DAY;
        if now < goes - DISK_MARGIN_DAYS * DAY || self.waiting() {
            return Ok(());
        }
        let (means, act) = match self.read_price(machine) {
            Ok(_) if self.affords_start(true)? => {
                self.want(UP, KEEP_DISK.into())?;
                return self.first_start(machine);
            }
            Ok(_) => (
                "Its monthly limit is reached. Work there that is not pushed goes too.",
                "Say yes to a higher limit, or start the machine at the service.",
            ),
            Err(held) => {
                if let Unpriced::Higher(price) = held {
                    self.ask_price(price)?;
                }
                (
                    "The service states no price within your yes. Work there that is not pushed \
                     goes too.",
                    "Say yes to the new price, or start the machine at the service.",
                )
            }
        };
        self.tell(
            "disk",
            format!(
                "{}'s disk goes on {}, and yard can't wake it",
                shown_host(&host),
                utc_date(goes)
            ),
            means,
            act,
        )
    }

    /// It is up, so the service counts its disk's days from the next stop.
    pub(super) fn disk_kept(&mut self) -> Result<(), PassError> {
        self.want(ASLEEP, "idle: it was woken to keep its disk".into())?;
        self.go_to_sleep(None)
    }

    /// Its deadline, a person or the service stopped it. Its tickets stay.
    pub(super) fn stopped_unasked(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        let Pass { store, now, .. } = *self.pass;
        let host = self.row.host.clone();
        let passed = self.watch.deadline.filter(|at| *at <= now);
        let why = match (passed, machine.and_then(|m| m.stopped_reason.clone())) {
            (Some(_), _) => "it was stopped at its deadline".to_string(),
            (None, Some(reason)) => format!("{} stopped it: {reason}", self.row.service),
            (None, None) => "it stopped, and yard did not ask for it".to_string(),
        };
        let keep_disk = self.row.why == KEEP_DISK;
        let again = self.watch.unasked_at.is_some_and(|at| now - at < HOUR);
        self.want(ASLEEP, why.clone())?;
        self.watch.stopped_at = Some(passed.unwrap_or(now));
        hosts::end_jobs_there(store, self.pass.shared, &host, &why)?;
        if keep_disk {
            return Ok(());
        }
        self.watch.unasked_at = Some(now);
        if again {
            self.watch.held = true;
            self.tell(
                "unasked",
                format!("{} stopped twice within an hour: {why}", shown_host(&host)),
                "Yard wakes it no more, so its tickets wait.",
                "Look at the machine at the service.",
            )?;
        }
        Ok(())
    }

    /// Failed: one stop, then one start if it is wanted up, then the alert.
    pub(super) fn failed(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        match self.watch.recovery {
            0 => {
                if self.waiting() {
                    return Ok(());
                }
                self.watch.recovery = 1;
                if !self.wanted_up() {
                    self.watch.stop_sent_at = Some(self.pass.now);
                }
                self.save()?;
                if let Err(Failure::Busy(_)) = self.send("stop", |rental, id| rental.stop(id))? {
                    self.watch.recovery = 0;
                }
                Ok(())
            }
            1 if self.wanted_up() => {
                let Ok(price) = self.read_price(machine) else {
                    return self.stays_failed();
                };
                self.watch.recovery = 2;
                match self.start(price)? {
                    Start::Sent => Ok(()),
                    Start::Later if self.waiting() => {
                        self.watch.recovery = 1;
                        Ok(())
                    }
                    Start::Later => Ok(()),
                    Start::Refused(_) => self.stays_failed(),
                }
            }
            _ => self.stays_failed(),
        }
    }

    pub(super) fn stays_failed(&mut self) -> Result<(), PassError> {
        self.watch.recovery = 2;
        let since = *self.watch.down_since.get_or_insert(self.pass.now);
        self.alert_down(since)
    }
}
