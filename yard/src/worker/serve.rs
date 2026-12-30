//! A worker's connection to yardd: registering, token rotation, heartbeats
//! and logs.

use std::fs;
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::ports::PortError;
use protocol::{JobDirState, JobEntry, Message};
use tools::Tools;

use super::*;

impl Worker {
    pub(crate) fn new(config: WorkerConfig) -> Result<Worker, WorkerError> {
        bare_root(&config.bare())?;
        let token =
            fs::read_to_string(&config.token_file).map_err(|source| WorkerError::Token {
                path: config.token_file.clone(),
                source,
            })?;
        Ok(Worker {
            relay: calls::relay::Pending::default(),
            sends: SendOrder::default(),
            token: Mutex::new(token.trim().to_string()),
            gate: rotate::TokenGate::default(),
            skip_next: AtomicBool::new(false),
            rotation: Mutex::new(Rotation::default()),
            rotate_rest: ROTATE_REST,
            rotate_pause: BACKOFF_MIN,
            #[cfg(test)]
            rotate_with: Mutex::new(None),
            #[cfg(test)]
            version: Mutex::new(protocol::VERSION.to_string()),
            #[cfg(test)]
            faults: Mutex::new(Vec::new()),
            #[cfg(test)]
            fault_hits: AtomicU64::new(0),
            #[cfg(test)]
            stop_hold: Mutex::new(None),
            #[cfg(test)]
            pushed_with: Mutex::new(Vec::new()),
            #[cfg(test)]
            rotates_begun: AtomicU64::new(0),
            #[cfg(test)]
            acks_taken: AtomicU64::new(0),
            #[cfg(test)]
            log_looks: AtomicU64::new(0),
            path: None,
            ceiling: Mutex::new(Ceiling::of(&config)),
            hup: Arc::new(AtomicBool::new(false)),
            config,
            updating: Mutex::new(()),
            unanswered: Mutex::new(None),
            live: AtomicU64::new(0),
            connections: AtomicU64::new(0),
            writer: Mutex::new(None),
            unsent: Mutex::new(Vec::new()),
            registering: Mutex::new(None),
            current_link: Mutex::new(None),
            unsynced: AtomicBool::new(false),
            registered: AtomicU64::new(0),
            in_flight: AtomicU64::new(0),
            restart: AtomicBool::new(false),
            drain_waits: AtomicU64::new(0),
            lease_secs: AtomicU64::new(0),
            beats: Mutex::new(std::collections::HashMap::new()),
            logs: Mutex::new(std::collections::HashMap::new()),
            log_every: LOG_EVERY,
            heartbeat: HEARTBEAT,
            silence: SILENCE,
            backoff_min: BACKOFF_MIN,
            backoff_max: BACKOFF_MAX,
            warned: AtomicBool::new(false),
            tools_gate: std::sync::RwLock::new(()),
            finished: Mutex::new(Finished::default()),
            beat_gate: Mutex::new(()),
            #[cfg(test)]
            pretend_split: AtomicBool::new(false),
            #[cfg(test)]
            hold_beat: Mutex::new(None),
        })
    }

    /// The pause after `last` on this worker's [`backoff`].
    fn backoff(&self, last: Option<Duration>) -> Duration {
        backoff(last, self.backoff_min, self.backoff_max)
    }

    /// Connect, register and serve until the connection drops or is refused.
    pub(crate) fn connect_once(self: &Arc<Worker>) -> Result<(), WorkerError> {
        let addr = self.config.yardd.clone();
        let stream = TcpStream::connect(&addr).map_err(|source| WorkerError::Connect {
            addr: addr.clone(),
            source,
        })?;
        self.serve(stream)
    }

    /// Serve until killed or told to restart: reconnect after each drop,
    /// pausing `backoff_min` and doubling to `backoff_max` while
    /// attempts fail; a connection that registered starts the pause again.
    /// `Ok` means yardd sent `restart` and every call has answered.
    pub(crate) fn run(self: &Arc<Worker>) -> Result<(), WorkerError> {
        self.run_logging(&mut std::io::stderr())
    }

    /// [`Worker::run`], its `yard worker:` lines written to `log`.
    pub(crate) fn run_logging(self: &Arc<Worker>, log: &mut impl Write) -> Result<(), WorkerError> {
        if let Some(note) = rotate::cannot_rotate(&self.config.token_file) {
            let _ = writeln!(log, "yard worker: {note}");
        }
        log_start_notes(&self.config, log);
        let mut pause = None;
        loop {
            let before = self.connections.load(Ordering::SeqCst);
            let served = self.connect_once();
            if self.restarting() {
                return Ok(());
            }
            match served {
                // A refused token is tried again, reread from its files: a
                // rotate left half done, or a new token written by hand,
                // registers on a later try.
                Err(error @ WorkerError::ToolsWritable(_)) => return Err(error),
                Err(error) => drop(writeln!(log, "yard worker: {error}")),
                Ok(()) => drop(writeln!(log, "yard worker: yardd closed the connection")),
            }
            if self.registered.load(Ordering::SeqCst) > before {
                pause = None;
            }
            let next = self.backoff(pause);
            pause = Some(next);
            std::thread::sleep(next);
        }
    }

    /// Open a connection to the runner for one connection to yardd. Each
    /// job end it reports goes to yardd as `finished`.
    pub(super) fn link(self: &Arc<Worker>) -> Result<Arc<Link>, WorkerError> {
        // Each test worker gets an in-process runner, one per socket, so a
        // restarted worker finds the same runner. It starts here, as a
        // worker first reaches it, so it finds the job dirs a test set up.
        #[cfg(test)]
        tests::runner_for(&self.config);
        let worker = Arc::downgrade(self);
        let link = Link::connect(&self.config.runner, move |link, key, ended| {
            if let Some(worker) = worker.upgrade() {
                // The job leaves the count heartbeats send before its
                // `finished` goes, under the lock each heartbeat is sent
                // under.
                let mut finished = worker.lock_finished();
                finished.count += 1;
                let number = finished.count;
                finished.keys.insert(key.clone(), number);
                worker.send_finished(Message::Finished {
                    key: key.clone(),
                    ended,
                });
                drop(finished);
                // The version this job held may be free now. Its own thread:
                // the reader of this link is what answers the GC's calls.
                let link = link.clone();
                std::thread::spawn(move || worker.gc_tools(&link, Some(&key)));
            }
        })
        .map_err(|source| WorkerError::Runner {
            path: self.config.runner.clone(),
            source,
        })?;
        self.check_tools(&link)?;
        Ok(link)
    }

    /// The runner's user and group, when it runs as another user.
    pub(super) fn split(&self, link: &Link) -> Option<(u32, u32)> {
        #[cfg(test)]
        if self.pretend_split.load(Ordering::SeqCst) {
            // SAFETY: neither call can fail.
            return Some(unsafe { (libc::geteuid(), libc::getegid()) });
        }
        link.split
    }

    /// With the runner split, refuse to start when its user can write the
    /// tools dir. A one-user host cannot keep its jobs off it: it says so
    /// once. Either way, drop what an install the worker died in left.
    pub(super) fn check_tools(&self, link: &Link) -> Result<(), WorkerError> {
        let Some(root) = &self.config.tools else {
            return Ok(());
        };
        let tools = Tools::new(root);
        tools.clean_staging();
        match self.split(link) {
            Some((uid, gid)) => match tools.writable_by(uid, &tools::groups_of(uid, gid)) {
                Ok(Some(path)) => Err(WorkerError::ToolsWritable(path)),
                Ok(None) => Ok(()),
                Err(reason) => Err(WorkerError::ToolsUnchecked(root.clone(), reason)),
            },
            None => {
                if !self.warned.swap(true, Ordering::SeqCst) {
                    eprintln!(
                        "yard worker: the runner runs as the worker's own user, so jobs on this \
                         host can change their tools under {}",
                        root.display()
                    );
                }
                Ok(())
            }
        }
    }

    /// Register on `stream` and answer its calls until it drops. The calls
    /// go to the runner on a connection of their own, closed when this one
    /// ends.
    pub(crate) fn serve(self: &Arc<Worker>, stream: TcpStream) -> Result<(), WorkerError> {
        let link = self.link()?;
        *self
            .current_link
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(link.clone());
        let served = self.serve_with(stream, &link);
        link.close();
        *self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        served
    }

    pub(super) fn serve_with(
        self: &Arc<Worker>,
        stream: TcpStream,
        link: &Arc<Link>,
    ) -> Result<(), WorkerError> {
        let protocol = |e: std::io::Error| WorkerError::Protocol(e.to_string());
        let number = self.connections.fetch_add(1, Ordering::SeqCst) + 1;
        stream
            .set_read_timeout(Some(self.silence))
            .map_err(protocol)?;
        let mut writer = stream.try_clone().map_err(protocol)?;
        // What an earlier connection held back is this one's `register`'s
        // to report, from the runner's jobs.
        self.lock_unsent().clear();
        *self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Some((number, stream.try_clone().map_err(protocol)?));
        let jobs = self
            .jobs(link)
            .map_err(|e| WorkerError::Protocol(format!("listing the runner's jobs: {e}")))?;
        let guards = self
            .guards(link)
            .map_err(|e| WorkerError::Protocol(format!("listing the runner's guards: {e}")))?;
        let sent = SystemTime::now();
        let (token, from_next) = self.presented();
        // A rotate's new token: no push uses the old one from here until the
        // worker has registered with the new one and renamed it.
        if from_next {
            self.gate.begin();
        }
        let ending = Ending(&self.gate);
        let register = Message::Register {
            host: self.config.host.clone(),
            token: token.clone(),
            version: self.version(),
            build: protocol::BUILD.to_string(),
            clones: self.config.clones.clone(),
            worktrees: self.config.worktrees.clone(),
            pinned: self.config.tools.is_some(),
            tools: self
                .config
                .tools
                .as_ref()
                .and_then(|root| Tools::new(root).current()),
            guards,
            update: self.last_update(),
            jobs: protocol::bounded_jobs(jobs, protocol::REGISTER_JOBS_BUDGET),
            scope: protocol::Scope {
                review: self.config.review,
            },
        };
        writer
            .write_all(register.line().as_bytes())
            .map_err(protocol)?;
        let mut reader = BufReader::new(stream);
        let stop = match read(&mut reader).map_err(protocol)? {
            Some(Message::Registered {
                lease_secs,
                stop,
                token_expires_at,
            }) => {
                self.registered.store(number, Ordering::SeqCst);
                self.lease_secs.store(lease_secs, Ordering::SeqCst);
                // `registered` answers the `register` sent at `sent`.
                self.renew(sent);
                if let Err(error) = self.took(&token, from_next) {
                    // The token is not the worker's until `token_file` holds
                    // it: no push runs meanwhile, and the next register,
                    // with `.next` still there, finishes the rotate.
                    std::mem::forget(ending);
                    return Err(WorkerError::Protocol(error));
                }
                drop(ending);
                if let Some(expires_at) = token_expires_at {
                    self.consider_rotate(number, expires_at);
                }
                stop
            }
            Some(Message::Refused { reason, update }) => {
                // A refusal removes nothing: the next try is the other file's
                // token, and the one after this one's again.
                self.skip_next.store(from_next, Ordering::SeqCst);
                if let Some(order) = update {
                    // yardd's place for this connection is not held while
                    // the helper works, and no push waits on it.
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    drop(ending);
                    self.update_as_refused(&order);
                }
                return Err(WorkerError::Refused(reason));
            }
            other => {
                return Err(WorkerError::Protocol(format!(
                    "expected registered: {other:?}"
                )));
            }
        };
        // Before any other call is served: stop each job yardd named, and
        // tombstone each that has not started, so it never does. One that
        // cannot be stopped ends the connection: the next `register` lists
        // it again, and no call is served meanwhile.
        #[cfg(test)]
        if let Some(held) = self
            .stop_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = held.recv();
        }
        for key in &stop {
            if let Err(error) = stop_named(link, key) {
                eprintln!("yard worker: stopping {key}, as yardd asked: {error}");
                return Err(WorkerError::Protocol(format!(
                    "could not stop {key}, as yardd asked: {error}"
                )));
            }
        }
        self.lock_beats().clear();
        let mut live = writer.try_clone().map_err(protocol)?;
        let mut held = self.lock_writer();
        for message in self.lock_unsent().drain(..) {
            let _ = live.write_all(message.line().as_bytes());
        }
        *held = Some((number, live));
        drop(held);
        self.live.store(number, Ordering::SeqCst);
        // A `SIGHUP` while no connection was live is still owed its reread:
        // the first `capacity` of this connection must carry the new ceiling.
        if self.hup.swap(false, Ordering::SeqCst) {
            self.reload();
        }
        self.send_capacity(link);
        self.gc_tools(link, None);
        self.heartbeats(number, link.clone());
        // What yardd holds of each log is asked again on each connection.
        self.lock_logs().clear();
        self.ship_logs(number, link.clone());
        let reloads = self.reloads(number, link.clone());
        // A read that times out, after `silence` with no line, ends it.
        while let Ok(Some(message)) = read(&mut reader) {
            let arrived = Instant::now();
            match message {
                Message::RoleCommandReply { id, response } => {
                    self.relay.reply(id, response);
                    continue;
                }
                Message::Restart => {
                    self.restart.store(true, Ordering::SeqCst);
                    break;
                }
                Message::HeartbeatAck {
                    seq,
                    token_expires_at,
                } => {
                    let beat = self.lock_beats().remove(&seq);
                    if let Some(sent) = beat {
                        self.renew(sent);
                    }
                    if let Some(expires_at) = token_expires_at {
                        self.consider_rotate(number, expires_at);
                    }
                    #[cfg(test)]
                    self.acks_taken.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                Message::LogNext {
                    job,
                    next,
                    closed,
                    refused,
                } => {
                    self.log_next(job.clone(), next, closed, refused);
                    if refused {
                        match link.value(Message::LogRefused {
                            id: 0,
                            key: job.clone(),
                            mark: true,
                        }) {
                            Ok(_) => {
                                if let Some(cursor) = self.lock_logs().get_mut(&job) {
                                    cursor.refusal_saved = true;
                                }
                            }
                            Err(error) => {
                                eprintln!("yard worker: marking refused log {job}: {error}")
                            }
                        }
                    }
                    continue;
                }
                _ => {}
            }
            let worker = self.clone();
            let link = link.clone();
            // A send's answer can wait on a tool call for as long as it
            // runs, so a restart does not wait for one: its answer is lost
            // with the connection, and yardd counts it not delivered.
            if let Message::Send { id, key, text } = message {
                // The turn is taken here, in the order the messages came.
                let ticket = self.sends.ticket(&key);
                std::thread::spawn(move || worker.send_message(number, id, &key, &text, ticket));
                continue;
            }
            self.in_flight.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                worker.call(number, &link, message, arrived);
                worker.in_flight.fetch_sub(1, Ordering::SeqCst);
            });
        }
        // A restart reads no more calls, and lets each one in flight write
        // its record and answer on this connection before the process goes.
        while self.restarting() && self.in_flight.load(Ordering::SeqCst) > 0 {
            self.drain_waits.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
        }
        // A reconnect is a new connection: nothing this one carried starts.
        let _ = self
            .live
            .compare_exchange(number, 0, Ordering::SeqCst, Ordering::SeqCst);
        let mut held = self.lock_writer();
        if held.as_ref().is_some_and(|(n, _)| *n == number) {
            *held = None;
        }
        drop(held);
        if let Ok(stream) = reader.get_ref().try_clone() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        // Nothing this connection carried starts from here: close its runner
        // link now, not after the reload thread's sleep, so a call queued on
        // a ticket lock finds its connection gone when the lock frees.
        link.close();
        // Once this returns, a `SIGHUP` is the next connection's to answer.
        let _ = reloads.join();
        Ok(())
    }

    /// The token to register with, and whether it is `<token_file>.next`'s:
    /// `.next` while it holds one, unless the last try with it was refused,
    /// else `token_file`'s, read afresh at each try; what the worker last
    /// held when neither file reads.
    pub(super) fn presented(&self) -> (String, bool) {
        let file = &self.config.token_file;
        let skip = self.skip_next.swap(false, Ordering::SeqCst);
        if !skip && let Some(next) = rotate::read_token(&rotate::next_path(file)) {
            return (next, true);
        }
        let token = rotate::read_token(file).unwrap_or_else(|| self.token());
        (token, false)
    }

    /// The token the worker's pushes and the processes it starts use.
    pub(crate) fn token(&self) -> String {
        self.token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a test made `step` fail.
    pub(super) fn fault(&self, step: &str) -> std::io::Result<()> {
        #[cfg(test)]
        if self
            .faults
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&step)
        {
            self.fault_hits.fetch_add(1, Ordering::SeqCst);
            return Err(std::io::Error::other(format!(
                "{step} failed, as the test asked"
            )));
        }
        let _ = step;
        Ok(())
    }

    /// yardd registered the worker with `token`. A `.next` token is renamed
    /// over `token_file` and its directory synced, and only then is it the
    /// worker's own: when either fails the worker serves nothing on this
    /// connection and the next register, with `.next` or the renamed
    /// `token_file`, finishes the rotate. Registered with `token_file`, a
    /// `.next` left is a rotate that never completed, and is removed.
    pub(super) fn took(&self, token: &str, from_next: bool) -> Result<(), String> {
        let file = &self.config.token_file;
        let next = rotate::next_path(file);
        let dir = rotate::dir_of(file);
        let sync = || {
            self.fault("sync")
                .and_then(|()| rotate::sync_dir(dir))
                .map_err(|e| format!("syncing {}: {e}", dir.display()))
        };
        if from_next {
            let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            rotation.succeeded = Some(Instant::now());
            rotation.failed = None;
            rotation.registering = false;
            drop(rotation);
            self.fault("rename")
                .and_then(|()| fs::rename(&next, file))
                .map_err(|e| format!("renaming {} over {}: {e}", next.display(), file.display()))?;
            // A rename that is not synced can be undone by a crash, after
            // yardd revoked the old token: until it is, it is not done.
            if let Err(error) = sync() {
                self.unsynced.store(true, Ordering::SeqCst);
                return Err(error);
            }
        } else {
            // Registered with `token_file` after a rotate hung up: its
            // `.next` was not taken, so the rotate failed.
            let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            if std::mem::take(&mut rotation.registering) {
                let pause = self.rotate_pause(rotation.failed);
                rotation.failed = Some((Instant::now(), pause));
            }
            drop(rotation);
            if self.unsynced.load(Ordering::SeqCst) {
                sync()?;
                self.unsynced.store(false, Ordering::SeqCst);
            }
            if next.exists() {
                match fs::remove_file(&next) {
                    Ok(()) => eprintln!(
                        "yard worker: registered with {}: removed {}, a rotate that did not complete",
                        file.display(),
                        next.display()
                    ),
                    Err(error) => eprintln!("yard worker: removing {}: {error}", next.display()),
                }
            }
        }
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) = token.to_string();
        Ok(())
    }

    /// The pause before the next rotate after one that failed, `last` the
    /// failure before it: [`backoff`]'s, from [`Worker::rotate_pause`].
    pub(super) fn rotate_pause(&self, last: Option<(Instant, Duration)>) -> Duration {
        last.map_or(self.rotate_pause, |(_, pause)| {
            (pause * 2).min(self.backoff_max.max(self.rotate_pause))
        })
    }

    /// With fewer than [`rotate::ROTATE_DAYS`] left on the token yardd says
    /// expires at `expires_at`, rotate it on its own thread: never within a
    /// [`Worker::rotate_rest`] of a rotate that ended in `registered`, and
    /// after one that failed, again once its [`Worker::rotate_pause`] is over.
    pub(super) fn consider_rotate(self: &Arc<Worker>, number: u64, expires_at: i64) {
        let now = i64::try_from(epoch_ms(SystemTime::now())).unwrap_or(i64::MAX);
        if !rotate::due(expires_at, now) {
            return;
        }
        let mut rotation = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
        let rested = rotation
            .succeeded
            .is_some_and(|at| at.elapsed() < self.rotate_rest);
        let pausing = rotation
            .failed
            .is_some_and(|(at, pause)| at.elapsed() < pause);
        if rotation.busy || rotation.registering || rested || pausing {
            return;
        }
        rotation.busy = true;
        drop(rotation);
        #[cfg(test)]
        self.rotates_begun.fetch_add(1, Ordering::SeqCst);
        let worker = self.clone();
        std::thread::spawn(move || {
            let rotated = worker.rotate(number);
            let mut rotation = worker
                .rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            rotation.busy = false;
            if !rotated {
                let pause = worker.rotate_pause(rotation.failed);
                rotation.failed = Some((Instant::now(), pause));
            }
        });
    }

    /// Ask yardd for a new token, write it to `.next` and sync it, then hang
    /// up connection `number`, so the worker registers with it. The gate is
    /// held from before the ask until that register is answered; a failure
    /// gives it up, and the old token stays live.
    pub(super) fn rotate(&self, number: u64) -> bool {
        self.gate.begin();
        let file = &self.config.token_file;
        let rotated = self.ask_rotate().and_then(|token| {
            // Before `.next` exists, so the register that takes it, however
            // soon, finds this set and clears it.
            self.rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .registering = true;
            self.fault("write")
                .and_then(|()| rotate::write_next_with(file, &token, |step| self.fault(step)))
                .map_err(|e| format!("writing {}: {e}", rotate::next_path(file).display()))
        });
        match rotated {
            Ok(()) => {
                eprintln!("yard worker: rotated the worker token; registering with it");
                self.hang_up(number);
                true
            }
            Err(error) => {
                self.rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .registering = false;
                eprintln!("yard worker: rotating the worker token: {error}");
                self.gate.end();
                false
            }
        }
    }

    /// The new token `yard token rotate` gives for the worker's own.
    pub(super) fn ask_rotate(&self) -> Result<String, String> {
        let token = self.token();
        #[cfg(test)]
        if let Some(with) = self
            .rotate_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return with(&token);
        }
        let command = crate::cli::Command::Token {
            command: crate::cli::TokenCommand::Rotate,
        };
        let text = ask_yardd(&self.config, &token, command).map_err(|e| e.to_string())?;
        Some(text)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "yardd gave no token".to_string())
    }

    /// Close connection `number` to yardd, if it is the live one: its read
    /// ends and [`Worker::run`] connects again.
    pub(super) fn hang_up(&self, number: u64) {
        if let Some((n, writer)) = self.lock_writer().as_ref()
            && *n == number
        {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
        // Still registering, when the stop yardd named takes long: the live
        // writer is not there yet, and the connection is hung up all the same.
        if let Some((n, stream)) = self
            .registering
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && *n == number
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Whether yardd sent `restart`.
    pub(crate) fn restarting(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }

    pub(super) fn lock_writer(&self) -> std::sync::MutexGuard<'_, Option<(u64, TcpStream)>> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn lock_finished(&self) -> MutexGuard<'_, Finished> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn lock_beats(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<u64, SystemTime>> {
        self.beats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write the lease: `sent`, when yardd's answer was asked for, plus the
    /// `lease_secs` yardd gave. yardd counts its own view of the lease from
    /// its answer, which is no earlier, so the host's never ends later.
    pub(super) fn renew(&self, sent: SystemTime) {
        let secs = self.lease_secs.load(Ordering::SeqCst);
        let until = epoch_ms(sent + Duration::from_secs(secs));
        let path = self.config.lease();
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let dir = path.parent().unwrap_or(Path::new("/"));
        let written = fs::create_dir_all(dir)
            .and_then(|()| fs::write(&temp, until.to_string()))
            .and_then(|()| fs::rename(&temp, &path));
        if let Err(error) = written {
            eprintln!("yard worker: writing {}: {error}", path.display());
        }
    }

    pub(super) fn lock_unsent(&self) -> MutexGuard<'_, Vec<Message>> {
        self.unsent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send a job's `finished` on the live connection, or hold it for the
    /// connection being registered to send once it is live.
    pub(super) fn send_finished(&self, message: Message) {
        let mut writer = self.lock_writer();
        match writer.as_mut() {
            Some((_, live)) => {
                let _ = live.write_all(message.line().as_bytes());
            }
            None => self.lock_unsent().push(message),
        }
    }

    /// Send on the live connection; dropped when there is none.
    pub(super) fn send(&self, message: &Message) {
        if let Some((_, writer)) = self.lock_writer().as_mut() {
            let _ = writer.write_all(message.line().as_bytes());
        }
    }

    /// Send this host's ceiling and the repos it has clones of. The clones
    /// are the runner's user's: the runner lists them.
    pub(super) fn send_capacity(&self, link: &Link) {
        let Ceiling {
            lanes,
            builds,
            jobs,
            only_marked,
            ..
        } = *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner);
        let repos = link
            .value(Message::Repos { id: 0 })
            .and_then(|listed| {
                serde_json::from_value(listed)
                    .map_err(|e| failed(format!("the runner's repos: {e}")))
            })
            .unwrap_or_else(|error| {
                eprintln!("yard worker: listing the runner's clones: {error}");
                Vec::new()
            });
        self.send(&Message::Capacity {
            lanes,
            builds,
            jobs,
            repos,
            only_marked,
            refuse_harness: self.config.refuse_harness.clone(),
            check_env: self.config.check_env.clone(),
            test_threads: Some(self.config.test_threads),
            os: Some(crate::config::own_os().to_string()),
            split: self.split(link).is_some(),
        });
    }

    /// What this host reads of its disks, memory and CPU now, under the CPU
    /// ceiling as last read.
    pub(super) fn gauges(&self) -> crate::gauges::Gauges {
        let mut gauges = self.config.gauges();
        gauges.max_cpu_pressure = self.ceiling().max_cpu_pressure;
        gauges
    }

    pub(super) fn ceiling(&self) -> Ceiling {
        *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A check's threads are this host's `build_threads` as last read
    /// (repos.md, Amendment 2026-12-12), whatever yardd's order carried.
    pub(super) fn set_build_threads(&self, order: &mut crate::ports::job_runner::live::Order) {
        if let Some(check) = order.check.as_mut() {
            check.build_threads = self.ceiling().build_threads;
        }
    }

    /// Reread the config's ceilings, `only_marked`, `max_cpu_pressure` and
    /// `build_threads`: on a `SIGHUP`, from the file it came from. Other
    /// keys take a restart. A config that no longer loads keeps
    /// the ceilings it had.
    pub(super) fn reload(&self) {
        let Some(path) = &self.path else {
            return;
        };
        match WorkerConfig::load(path) {
            Ok(config) => {
                *self.ceiling.lock().unwrap_or_else(PoisonError::into_inner) = Ceiling::of(&config);
            }
            Err(error) => eprintln!("yard worker: rereading the config: {error}"),
        }
    }

    /// While connection `number` is live, check each second for a `SIGHUP`
    /// and answer it with a fresh `capacity`.
    pub(super) fn reloads(
        self: &Arc<Worker>,
        number: u64,
        link: Arc<Link>,
    ) -> std::thread::JoinHandle<()> {
        let worker = self.clone();
        std::thread::spawn(move || {
            while worker.live.load(Ordering::SeqCst) == number {
                std::thread::sleep(Duration::from_secs(1));
                if worker.hup.swap(false, Ordering::SeqCst) {
                    worker.reload();
                    worker.send_capacity(&link);
                }
            }
        })
    }

    /// A heartbeat as the connection opens, then one every [`HEARTBEAT`]
    /// while connection `number` is live, each with the time it went, for
    /// its ack to renew the lease from. The first goes at once so yardd has
    /// the host's reading of its disks and memory before it places a ticket
    /// there (`docs/design/repos.md`, section 5).
    pub(super) fn heartbeats(self: &Arc<Worker>, number: u64, link: Arc<Link>) {
        let worker = self.clone();
        std::thread::spawn(move || {
            let mut seq = 0;
            loop {
                if seq > 0 {
                    std::thread::sleep(worker.heartbeat);
                }
                if worker.live.load(Ordering::SeqCst) != number {
                    return;
                }
                // A runner that crashed or restarted closed this link for
                // good. Hang up on yardd so the worker reconnects, which
                // opens a link to the runner that is there now and
                // registers with the jobs it has; until then the host would
                // show connected and run nothing.
                if !link.is_alive() {
                    eprintln!("yard worker: the runner's connection closed; reconnecting");
                    worker.hang_up(number);
                    return;
                }
                let _gate = worker
                    .beat_gate
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if worker.live.load(Ordering::SeqCst) != number {
                    return;
                }
                seq += 1;
                let read_after = worker.lock_finished().count;
                // A listing that failed proves nothing about which jobs
                // are gone: it counts none and lets no finished job go.
                let listed = worker.jobs(&link).ok();
                let listed_ok = listed.is_some();
                let running: std::collections::HashSet<String> = listed
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|job| job.state == JobDirState::Running)
                    .map(|job| job.key)
                    .collect();
                let gauges = Some(worker.gauges());
                // A listing that failed names no guards, and yardd drops
                // no hold on it.
                let guards = worker.guards(&link).ok().flatten();
                #[cfg(test)]
                if !running.is_empty() {
                    let held = worker
                        .hold_beat
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    if let Some((built, release)) = held {
                        let _ = built.send(());
                        let _ = release.recv();
                    }
                }
                // A job whose `finished` went while the jobs were read, or
                // after, is not counted: a heartbeat sent after a job's
                // `finished` never counts it. The runner may still list it
                // running a moment past its end (a check's base run).
                let mut finished = worker.lock_finished();
                if listed_ok {
                    finished
                        .keys
                        .retain(|key, number| *number > read_after || running.contains(key));
                }
                let running = running
                    .iter()
                    .filter(|key| !finished.keys.contains_key(*key))
                    .count() as u32;
                worker.lock_beats().insert(seq, SystemTime::now());
                worker.send(&Message::Heartbeat {
                    seq,
                    running,
                    gauges,
                    guards,
                });
                drop(finished);
            }
        });
    }

    pub(super) fn lock_logs(
        &self,
    ) -> MutexGuard<'_, std::collections::HashMap<String, logs::LogCursor>> {
        self.logs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// While connection `number` is live, send yardd each model job's new
    /// session log events every [`Worker::log_every`].
    pub(super) fn ship_logs(self: &Arc<Worker>, number: u64, link: Arc<Link>) {
        let worker = self.clone();
        std::thread::spawn(move || {
            loop {
                if worker.live.load(Ordering::SeqCst) != number || !link.is_alive() {
                    return;
                }
                worker.ship_logs_once(&link);
                #[cfg(test)]
                worker.log_looks.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(worker.log_every);
            }
        });
    }

    /// Every job dir the runner has and how it stands. A `launch` still
    /// held from a connection that dropped is not listed: the runner refuses
    /// it once it reaches the lock, because its connection is closed.
    pub(super) fn jobs(&self, link: &Link) -> Result<Vec<JobEntry>, PortError> {
        let listed = link.value(Message::Jobs { id: 0 })?;
        serde_json::from_value(listed).map_err(|e| failed(format!("the runner's jobs: {e}")))
    }

    /// The keys of the slot guards the runner finds running, or `None` when
    /// it could not tell. Only the runner can enter the lane user's
    /// worktrees, where their files are.
    pub(super) fn guards(&self, link: &Link) -> Result<Option<Vec<String>>, PortError> {
        let listed = link.value(Message::Cache {
            id: 0,
            call: protocol::CacheCall::Guards,
        })?;
        serde_json::from_value(listed).map_err(|e| failed(format!("the runner's guards: {e}")))
    }
}
