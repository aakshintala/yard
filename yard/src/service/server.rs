//! The CLI's socket. One request per connection: a JSON line holding the
//! parsed command and its stdin, answered by one JSON line.
//!
//! The one line that is not a command is [`BUILD_QUERY`], which asks a
//! `yardd` that is up which build it is.
//!
//! A request is at most [`MAX_REQUEST`] bytes and must arrive within
//! [`REQUEST_TIMEOUT`]. At most [`MAX_CONNECTIONS`] connections are open at
//! once, a `wait` or `run` in progress among them; one over the cap gets an
//! error answer and is closed.

use crate::StoreConfig;
use crate::ports::github::reader::reading;
#[cfg(test)]
use crate::store::testing::TicketEvents;
use std::io::{BufReader, ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::actor::{self, Caller, Presented};
use super::authz::{self, Facts};
use super::daemon::named_thread;
use super::lines::{Deadline, read_line_max};
use super::owner::{owner_command, push_command};
use super::tokens::token_command;
use super::{Lanes, Shared};
use crate::cli::{
    BackupCommand, BuildCommand, CacheCommand, CliError, Command, ConfigCommand, HostCommand,
    JobCommand, LaneCommand, Output, ParkCommand, RepoCommand, RepoLookArgs, RestartCommand,
    ReviewCommand, SlotCommand, StateCommand, TicketCommand, ToolsCommand, UntilArg, adopted,
    named, set_by, stop_jobs, variant_args::*,
};
use crate::conductor::ParkReason;
use crate::config::Enforce;
use crate::ports::clock::Clock;
use crate::store::{Store, StoreError};
use crate::types::{JobId, TicketId};

mod backup;
mod checks;
mod client;
mod commands;
mod deploy_gate;
mod failure;
mod status;
mod status_history;

pub use client::{ask, ask_url, ask_url_within, ask_within, park_bundle};
pub(crate) use client::{reply_url_within, reply_within};
pub use failure::{Failure, FailureCode};
pub(crate) use status::{gh_token, settings, status};

pub(super) use checks::deploying_text;
use checks::{
    adds_for_a_role, claimed_name, command_word, command_words, names_a_path, needs_confirmed,
    refuse_reserved, uploads_a_file, wakes_dispatcher,
};
use commands::waited_job;
use status::record_gh_token;

/// How a Unix-socket peer is named in the drop log before its token is read
/// (`docs/contracts.md`, "Dropped connections").
pub(crate) const UNIX: &str = "unix";

/// The address part of a network peer's `ip:port`.
pub(super) fn from_ip(from: &str) -> &str {
    from.rsplit_once(':').map_or(from, |(ip, _)| ip)
}

/// The longest request line, newline included. A ticket body is the largest
/// part of any request.
pub const MAX_REQUEST: u64 = 1 << 20;

/// The most connections open at once.
pub const MAX_CONNECTIONS: usize = 128;

/// How long a client has to send its whole request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a peer has to read the whole answer once it is ready, so one
/// that never reads frees its connection.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Serialize, Deserialize)]
pub struct Request {
    pub command: Command,
    /// What the command reads from stdin: a ticket body given as `-`.
    pub stdin: String,
    /// The caller's token. Never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("command", &self.command)
            .field("stdin", &self.stdin)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Ok(Output),
    Error(Failure),
}

/// Asks which build runs, answered `{"build": "<12 hex>"}` (null for a build
/// outside a git checkout). The deploy helper sends it as root, with no token,
/// to learn whether the `yardd` it just started works
/// (`docs/design/worker.md`, section 9a). A helper is never updated with
/// `yardd`, so neither line may change.
const BUILD_QUERY: &str = r#"{"build":true}"#;

pub(super) fn command_words_for_metrics(command: &crate::cli::Command) -> String {
    checks::command_words(command)
}

pub struct Server {
    pub config: crate::config::Live,
    pub clock: Arc<dyn Clock>,
    pub lanes: Arc<dyn Lanes>,
    pub shared: Arc<Shared>,
    /// How long a client has to send its whole request: [`REQUEST_TIMEOUT`]
    /// outside tests.
    pub request_timeout: Duration,
    /// How long a peer has to read the whole answer: [`RESPONSE_TIMEOUT`]
    /// outside tests.
    pub response_timeout: Duration,
}

mod relay;

impl Server {
    /// Answer connections until the listener fails, one thread each: a
    /// `yard run` can hold its connection for a whole pass.
    pub fn serve(self, listener: UnixListener) {
        let server = Arc::new(self);
        let open = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("yardd: accept: {error}");
                    continue;
                }
            };
            let _cpu = server.shared.work.cpu_span("socket accept");
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                let reason = format!("{MAX_CONNECTIONS} connections are open; answered busy");
                server.shared.drops.note(UNIX, &reason);
                // A short line into a fresh socket's buffer does not block.
                let busy = Response::Error(
                    format!("yardd has {MAX_CONNECTIONS} connections open; try again").into(),
                );
                let _ = serde_json::to_writer(&mut stream, &busy);
                let _ = stream.write_all(b"\n");
                continue;
            }
            let (server, open) = (server.clone(), open.clone());
            named_thread("request", move || {
                server.connection(stream);
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn connection(&self, stream: UnixStream) {
        let uid = actor::peer_uid(&stream);
        self.connection_of(stream, uid);
    }

    /// [`Server::connection`], of the peer whose uid is `uid`.
    fn connection_of(&self, stream: UnixStream, uid: std::io::Result<u32>) {
        let deadline = Deadline {
            stream: &stream,
            until: Some(Instant::now() + self.request_timeout),
        };
        let read = read_line_max(&mut BufReader::new(deadline), MAX_REQUEST);
        // The peer is named by its role once its token has been read.
        let mut peer = UNIX.to_string();
        let mut read_job = None;
        let unread = |reason: String| {
            self.shared.drops.note(UNIX, &reason);
            Response::Error(reason.into())
        };
        // Dropped once the answer is written.
        let mut measured = None;
        let response = match read {
            Ok(line) if line.trim_end() == BUILD_QUERY => {
                let build = super::deploy_pick::running_build();
                self.send(&stream, &peer, &json!({ "build": build }));
                return;
            }
            Ok(line) => match (serde_json::from_str::<Request>(&line), uid) {
                (Ok(request), Ok(uid)) => {
                    let guard = measured.insert(self.shared.requests.socket_guard(&*self.clock));
                    guard.kind(format!(
                        "command {}",
                        command_words_for_metrics(&request.command)
                    ));
                    let gone = &mut || peer_closed(&stream);
                    let (response, name, job) = self.respond_named(&request, uid, gone);
                    read_job = job;
                    if let Some(name) = name {
                        peer = format!("{UNIX} ({name})");
                    }
                    response
                }
                (Err(error), _) => unread(format!("bad request: {error}")),
                (_, Err(error)) => unread(format!("the peer's uid: {error}")),
            },
            Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                unread(format!(
                    "reading the request: no whole request within {} s",
                    self.request_timeout.as_secs()
                ))
            }
            Err(error) => unread(format!("reading the request: {error}")),
        };
        if self.send(&stream, &peer, &response) {
            self.delivered(read_job);
        }
    }

    /// The answer was written to its client: `read_job` is the helper job
    /// whose end it told the job's own role ([`waited_job`]), read only now.
    pub(super) fn delivered(&self, read_job: Option<JobId>) {
        let Some(job) = read_job else {
            return;
        };
        let read = Store::open_configured(&self.config.get(), self.clock.clone())
            .map_err(|error| error.to_string())
            .and_then(|store| crate::activations::helper_read(&store, job));
        if let Err(error) = read {
            eprintln!(
                "yardd: recording that helper job {} was read: {error}",
                job.0
            );
        }
    }

    /// Write one JSON line, or log why `peer` did not get it. Whether it was
    /// written.
    fn send(&self, stream: &UnixStream, peer: &str, answer: &impl Serialize) -> bool {
        let mut answer = serde_json::to_vec(answer).unwrap_or_default();
        answer.push(b'\n');
        let written = write_by(stream, &answer, Instant::now() + self.response_timeout);
        if let Err(error) = &written {
            // An OS failure cannot be made on demand: it logs through the limiter `drops::tests` tests.
            let reason = format!("its answer could not be written: {error}");
            self.shared.drops.note(peer, &reason);
        }
        written.is_ok()
    }

    /// Run one command, as a peer on yardd's own uid, and say how it went.
    pub fn answer(&self, request: &Request) -> Response {
        self.answer_from(request, actor::own_uid())
    }

    /// [`Server::answer`] for a peer running as `peer`.
    pub fn answer_from(&self, request: &Request, peer: u32) -> Response {
        self.respond(request, peer, &mut || false)
    }

    /// [`Server::answer_from`], for a waiter whose client may leave: `gone`
    /// tells the command to stop once nothing reads its answer.
    fn respond(&self, request: &Request, peer: u32, gone: &mut dyn FnMut() -> bool) -> Response {
        self.respond_named(request, peer, gone).0
    }

    /// [`Server::respond`], the caller's name once its token is read, and
    /// what [`Server::delivered`] takes once the answer is written.
    fn respond_named(
        &self,
        request: &Request,
        peer: u32,
        gone: &mut dyn FnMut() -> bool,
    ) -> (Response, Option<String>, Option<JobId>) {
        if let Some(refusal) = self.deploy_refusal(&request.command) {
            return (refusal, None, None);
        }
        if let Some(released) = self.release(request, request.token.as_deref()) {
            return (released, None, None);
        }
        let caller = self.caller(request, peer);
        let name = caller.as_ref().ok().map(|caller| caller.actor.name());
        let waited = caller.as_ref().ok().and_then(|by| waited_job(request, by));
        let response = self.respond_as(request, caller, None, gone);
        let read_job = waited.filter(|_| matches!(response, Response::Ok(_)));
        (response, name, read_job)
    }

    /// Answer `POST /v1/command`: `request` carries no token, `bearer` is
    /// the `Authorization: Bearer` token, and `from` the peer's address.
    /// Only a live lane or worker token is accepted, whatever `enforce`
    /// says; anything else is `unauthorized`, with no detail about which.
    /// The flag is whether the token was accepted, and the job is what
    /// [`Server::delivered`] takes once the answer is written.
    ///
    /// `gone` tells a waiting command to stop once its client has left.
    pub fn answer_bearer(
        &self,
        request: &Request,
        bearer: &str,
        from: &str,
        gone: &mut dyn FnMut() -> bool,
    ) -> (bool, Response, Option<JobId>) {
        self.answer_bearer_measured(request, bearer, from, gone, &mut || {})
    }

    pub(super) fn answer_bearer_measured(
        &self,
        request: &Request,
        bearer: &str,
        from: &str,
        gone: &mut dyn FnMut() -> bool,
        accepted: &mut dyn FnMut(),
    ) -> (bool, Response, Option<JobId>) {
        let refusal = self.deploy_refusal(&request.command);
        if refusal.is_none()
            && let Some(released) = self.release(request, Some(bearer))
        {
            accepted();
            return (true, released, None);
        }
        let caller = self.authenticating(bearer, || {
            if refusal.is_some() {
                Store::open_read_only(&self.config.get().database, self.clock.clone())
                    .and_then(|store| actor::resolve_bearer_unmarked(&store, bearer))
            } else {
                Store::open_configured(&self.config.get(), self.clock.clone())
                    .and_then(|store| actor::resolve_bearer(&store, bearer, from))
            }
        });
        let caller = match caller {
            Ok(Some(caller)) => caller,
            Ok(None) => {
                let reason = "refused: its bearer token is not a live lane or worker token";
                self.shared.drops.note(from_ip(from), reason);
                return (false, Response::Error("unauthorized".into()), None);
            }
            Err(error) => return (true, Response::Error(error.to_string().into()), None),
        };
        accepted();
        if let Some(refusal) = refusal {
            return (true, refusal, None);
        }
        let word = command_word(&request.command);
        eprintln!(
            "yardd: {word} from {} over the network",
            caller.actor.name()
        );
        let waited = waited_job(request, &caller);
        let response = self.respond_as(request, Ok(caller), Some(from), gone);
        let read_job = waited.filter(|_| matches!(response, Response::Ok(_)));
        (true, response, read_job)
    }

    /// Refuse before authentication can mark a token used, or a slot's
    /// release can write. A refused command leaves no store record.
    fn deploy_refusal(&self, command: &Command) -> Option<Response> {
        if !needs_confirmed(command) {
            return None;
        }
        let result = Store::open_read_only(&self.config.get().database, self.clock.clone())
            .and_then(|store| store.unconfirmed_deploy());
        match result {
            Ok(None) => None,
            Ok(Some(deploy)) => Some(Response::Error(Failure::from(&CliError::Deploying(
                deploying_text(&deploy),
            )))),
            Err(error) => Some(Response::Error(error.to_string().into())),
        }
    }

    /// `from` is the network peer's address; `None` for the socket.
    fn respond_as(
        &self,
        request: &Request,
        caller: Result<Caller, CliError>,
        from: Option<&str>,
        gone: &mut dyn FnMut() -> bool,
    ) -> Response {
        if let Err(error) = &caller {
            let peer = from.map_or(UNIX, from_ip);
            let word = command_word(&request.command);
            self.shared
                .drops
                .note(peer, &format!("refused {word}: {error}"));
        }
        // The activation whose token sent the command: a refusal is
        // recorded against it (roles.md section 4).
        let activation = match &caller {
            Ok(Caller {
                token: Presented::Valid(token),
                ..
            }) => token.activation_id,
            _ => None,
        };
        // A refusal for an unconfirmed deploy is recorded nowhere: the
        // command is as if never sent (worker.md, section 9a).
        let mut deploying = false;
        let result = caller.and_then(|caller| {
            // A refusal is logged with the caller's name, and where from.
            let refused = |refusal: &CliError| {
                let name = caller.actor.name();
                let peer = match from {
                    Some(from) => format!("{} ({name})", from_ip(from)),
                    None => format!("{UNIX} ({name})"),
                };
                let word = command_word(&request.command);
                self.shared
                    .drops
                    .note(&peer, &format!("refused {word}: {refusal}"));
            };
            if needs_confirmed(&request.command) {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                if let Some(deploy) = store.unconfirmed_deploy()? {
                    deploying = true;
                    return Err(CliError::Deploying(deploying_text(&deploy)));
                }
            }
            if from.is_some()
                && matches!(
                    request.command,
                    Command::Host {
                        command: HostCommand::Rent { .. }
                            | HostCommand::Sleep { .. }
                            | HostCommand::Delete { .. }
                            | HostCommand::List,
                    }
                )
            {
                let error =
                    CliError::Service("rented host commands are refused over the network".into());
                refused(&error);
                return Err(error);
            }
            refuse_reserved(&request.command).inspect_err(refused)?;
            if let Err(refusal) = self.admit(&request.command, &request.stdin, &caller) {
                refused(&refusal);
                // `gh-token` writes a row for every request, admission's
                // refusals included.
                if let Command::GhToken(GhTokenArgs { repo, .. }) = &request.command {
                    let _ = record_gh_token(&self.config.get(), &caller.actor, repo, "refused");
                }
                return Err(refusal);
            }
            // The record names the actor, never a name the caller typed.
            let mut request = request.clone();
            // A ticket's filer is who filed it: another actor's typed name
            // would send the missing-part note and the count to the wrong
            // role, so only admin, which may name a role, keeps its own.
            let files = matches!(
                request.command,
                Command::Ticket {
                    command: TicketCommand::New(_)
                }
            );
            let typed = files && matches!(caller.actor, super::actor::Actor::Admin);
            // `work edit` takes no `--by`: a request carrying one is
            // overwritten too.
            let overwrite = (files && !typed) || authz::edits_a_channel(&request.command);
            set_by(&mut request.command, &caller.actor.name(), overwrite);
            if let Command::Claim(ClaimArgs { holder, .. }) = &mut request.command
                && holder.is_none()
            {
                *holder = authz::claim_holder(&caller.actor);
            }
            // A token command can revoke a worker's token: it commits with
            // every worker's gate held, and the link that holds a dead token
            // is closed before the command returns, with no line from the
            // worker (identities.md, amendment 2026-12-06).
            match request.command {
                Command::Token { .. } => self
                    .shared
                    .workers
                    .revoking(|| self.execute(&request, &caller, from, gone)),
                _ => self.execute(&request, &caller, from, gone),
            }
        });
        if result.is_ok() && wakes_dispatcher(&request.command) {
            self.shared.wake.raise();
        }
        match result {
            Ok(output) => Response::Ok(output),
            Err(error) => {
                let error = Failure::from(&error);
                if let Some(activation) = activation.filter(|_| !deploying) {
                    let recorded = Store::open_configured(&self.config.get(), self.clock.clone())
                        .and_then(|store| {
                            if store.unconfirmed_deploy()?.is_none() {
                                store.record_refusal(
                                    activation,
                                    &command_words(&request.command),
                                    &error,
                                )?;
                            }
                            Ok(())
                        });
                    if let Err(failed) = recorded {
                        eprintln!("yardd: recording A-{activation}'s refusal: {failed}");
                    }
                }
                Response::Error(error)
            }
        }
    }

    /// `yard slot free` under a lane's token, whether the token is live or
    /// was revoked: a guard frees its slot once its command's process group
    /// is gone, and an owner's stop revokes the lane's token before that.
    /// The token names the lane, which may free only its own job's slots;
    /// nothing else a revoked token carries is accepted. `None` for any other
    /// request, which goes the usual way.
    fn release(&self, request: &Request, token: Option<&str>) -> Option<Response> {
        let Command::Build(BuildCommand::Slot {
            command: SlotCommand::Free { .. },
        }) = &request.command
        else {
            return None;
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone()).ok()?;
        let row = store.token_by_hash(&actor::hash(token?)).ok()??;
        if row.scope.get("relay").is_some() {
            return None;
        }
        self.release_token(request, &row)
    }

    /// Only the relay's attested route may use a retired helper's cleanup
    /// authority. Direct transports reject relay scope before reaching here.
    fn release_token(&self, request: &Request, row: &crate::store::Token) -> Option<Response> {
        let Command::Build(BuildCommand::Slot {
            command: free @ SlotCommand::Free { key, peak_mem_mb },
        }) = &request.command
        else {
            return None;
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone()).ok()?;
        let lane = match (actor::Kind::of(&row.identity), row.claim_gen) {
            (Some(actor::Kind::Lane | actor::Kind::Reviewer), Some(_))
            | (Some(actor::Kind::Helper), None) => {
                super::slot::caller(&row.identity, Some(&row.scope), free).ok()?
            }
            _ => return None,
        };
        eprintln!("yardd: slot free from {}", row.identity);
        Some(
            match super::slot::free(
                &self.config.get(),
                &store,
                &self.shared,
                lane,
                key,
                *peak_mem_mb,
            ) {
                Ok(output) => Response::Ok(output),
                Err(error) => Response::Error((&error).into()),
            },
        )
    }

    /// Run `resolve`, which marks `token` used. The first use of a worker's
    /// rotated token revokes the one it replaces: that commits with every
    /// worker's gate held, and the link on the old token closes with it
    /// ([`Workers::revoking`]).
    fn authenticating<T>(&self, token: &str, resolve: impl FnOnce() -> T) -> T {
        let rotated = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| store.token_by_hash(&actor::hash(token)))
            .ok()
            .flatten()
            .is_some_and(|row| row.replaces.is_some() && row.identity.starts_with("worker:"));
        match rotated {
            true => self.shared.workers.revoking(resolve),
            false => resolve(),
        }
    }

    /// Resolve who sent `request`, and log it.
    fn caller(&self, request: &Request, peer: u32) -> Result<Caller, CliError> {
        let caller = match &request.token {
            None => actor::resolve_without_token(peer, actor::own_uid()),
            Some(token) => {
                let looked_up = self.authenticating(token, || {
                    Store::open_configured(&self.config.get(), self.clock.clone())
                        .map_err(CliError::from)
                        .and_then(|store| {
                            Ok(actor::resolve(
                                &store,
                                &self.config.get(),
                                Some(token),
                                peer,
                                actor::own_uid(),
                            )?)
                        })
                });
                match looked_up {
                    Ok(caller) => caller,
                    // Opening the store takes the write lock. Under `off` and
                    // `warn` a busy store must not stop a command that does
                    // not need it, so run it as it would run with no token. A
                    // role token is the exception: the store says whether its
                    // role has left the config, so it is not run unchecked. A
                    // lane token is too: the store says whether it was
                    // revoked.
                    Err(error)
                        if !matches!(request.command, Command::Token { .. })
                            && !token.starts_with("yard_role_")
                            && !token.starts_with("yard_lane_")
                            && !token.starts_with("yard_reviewer_")
                            && !token.starts_with("yard_helper_")
                            && self.config.get().identity.enforce != Enforce::On =>
                    {
                        eprintln!("yardd: the token was not checked: {error}");
                        actor::resolve_without_token(peer, actor::own_uid())
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let name = caller.actor.name();
        let word = command_word(&request.command);
        eprintln!("yardd: {word} from {name}");
        if caller.token.is_rejected() {
            eprintln!("yardd: {word} from {name} carried a token that is not valid");
        }
        Ok(caller)
    }

    /// Hold `caller` to the table and to its own name. Under `on` a refusal
    /// is an error. Under `off` and `warn` it is logged and the command
    /// runs, except for the commands the identities design added, whose rows
    /// always hold.
    fn admit(&self, command: &Command, stdin: &str, caller: &Caller) -> Result<(), CliError> {
        let on = self.config.get().identity.enforce == Enforce::On;
        let name = caller.actor.name();
        let word = command_word(command);
        // A token that is missing from the store, expired, revoked or bound
        // to another uid: one answer, with no detail about which.
        if caller.token == Presented::Retired
            || (caller.token == Presented::Bad && (on || authz::always_applied(command)))
        {
            return Err(CliError::Service("unauthorized".to_string()));
        }
        // An `improve` activation's token permits only the run's reads and
        // writes (roles.md section 4).
        if !name.starts_with("helper:")
            && let Presented::Valid(token) = &caller.token
            && let Some(activation) = token.activation_id
        {
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
            let row = store.activation(activation)?;
            if on
                && row.subject == "improve"
                && let Some(refusal) = crate::improve::refusal(&store, &name, command, stdin)
            {
                return Err(CliError::Service(refusal));
            }
            // A `status` activation's token permits its reads and its note
            // (roles.md section 3).
            if let Ok(subject) = crate::store::Subject::parse(&row.subject)
                && subject.kind == crate::store::SubjectKind::Status
                && let Some(refusal) =
                    crate::status_note::refusal(&store, subject.id.unwrap_or_default(), command)
            {
                return Err(CliError::Service(refusal));
            }
            // A `standup` activation's token permits a reply in its topic,
            // and the chair's the ledger, the summary and the close.
            if on
                && row.subject != "improve"
                && let Some(standup) = row.standup
                && let Some(refusal) = crate::standup::refusal(&store, &name, standup, command)
            {
                return Err(CliError::Service(refusal));
            }
        }
        // A reviewer job's token ends its own job and runs its builds, and
        // nothing else, under every `enforce` value (pipeline.md, section 2).
        if name.starts_with("reviewer:") && !authz::reviewer_may(command) {
            // It is told who may edit a channel (console-api.md, Channels).
            let why = match authz::edits_a_channel(command) {
                true => authz::CHANNEL_EDITORS,
                false => authz::REVIEWER_ONLY,
            };
            return Err(CliError::Service(format!("{name} may not {why}")));
        }
        // The owner token runs its own helper jobs and a role's reads, and
        // nothing else, under every `enforce` value (identities.md, section
        // 1). Not the console's passkey owner, who is `Actor::Owner`.
        if matches!(&caller.actor, actor::Actor::Identity(identity) if identity == actor::OWNER_IDENTITY)
            && !authz::owner_token_may(command)
        {
            let only = authz::OWNER_TOKEN_ONLY;
            return Err(CliError::Service(format!("{name} may not {only}")));
        }
        // A lane sets no priority, whatever `--by` it types, under every
        // `enforce` value.
        if name.starts_with("lane:") && authz::sets_priority(command) {
            return Err(CliError::Service(format!(
                "{name} may not set a ticket's priority"
            )));
        }
        // Nor marks a ticket as fixing main (order.md, section 4).
        if name.starts_with("lane:") && authz::marks_fixes_main(command) {
            return Err(CliError::Service(format!(
                "{name} may not mark a ticket as fixing main"
            )));
        }
        // A lane never posts: its text can come from a repository
        // (console-api.md, The board, "Who may post").
        if name.starts_with("lane:") && matches!(command, Command::Post(_)) {
            return Err(CliError::Service(format!(
                "{name} may not post to the board: a lane asks through its job's result"
            )));
        }
        // Nor files a ticket with a host mark, as it may not run `ticket mark`.
        if name.starts_with("lane:") && authz::sets_host_mark(command) {
            return Err(CliError::Service(format!(
                "{name} may not mark a ticket for a host"
            )));
        }
        let refusals = [
            authz::authorize(
                &caller.actor,
                command,
                &StoreFacts(self),
                &self.config.get(),
            )
            .err(),
            claimed_name(command)
                .filter(|claimed| *claimed != name)
                // Admin adds a commitment or lesson for any role: the
                // `--role` names the owner of the row, not the caller.
                .filter(|_| !(name == "admin" && adds_for_a_role(command)))
                // Admin uploads a post's file as the role it posts `--from`.
                .filter(|_| !(name == "admin" && uploads_a_file(command)))
                // Admin writes a post as a role (not the owner), the sender
                // its `--file` uploads are made as (t-837, D-837-1).
                .filter(|claimed| {
                    !(name == "admin"
                        && matches!(command, Command::Post(_) | Command::Edit(_))
                        && *claimed != crate::store::OWNER)
                })
                // A role whose session shares yardd's uid reaches the socket
                // as admin (identities.md): its note to the lane names the
                // role it is, as the post to the owner it may send does.
                .filter(|claimed| {
                    !(name == "admin"
                        && authz::notes_the_lane(command)
                        && self.config.get().grants(claimed).is_some())
                })
                // So does its entry write (roles.md, section 2d): the store
                // holds the named role to the write rule. And its standing
                // report, which the config's owner check then holds.
                .filter(|claimed| {
                    !(name == "admin"
                        && matches!(command, Command::Entry { .. } | Command::Report { .. })
                        && self.config.get().grants(claimed).is_some())
                })
                .map(|claimed| {
                    authz::Refusal(format!(
                        "{word} names {claimed} but the caller is {name}: leave the name out"
                    ))
                }),
        ];
        for refusal in refusals.into_iter().flatten() {
            if on || name.starts_with("helper:") || authz::always_applied(command) {
                return Err(CliError::Service(refusal.to_string()));
            }
            eprintln!("yardd: not enforced: {word} from {name}: {refusal}");
        }
        Ok(())
    }

    /// `yard skill`, with a role held to its own output cap.
    #[inline(never)]
    fn skill(
        &self,
        command: &crate::cli::SkillCommand,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let config = self.config.get();
        let role = match &caller.actor {
            actor::Actor::Identity(identity) => crate::values::authority::role_of(identity),
            _ => None,
        };
        let cap = role.map(|role| crate::cli::skill::output_cap(&config, role));
        let activation = match &caller.token {
            Presented::Valid(token) if role.is_some() => token.activation_id,
            _ => None,
        };
        let pin = match activation {
            Some(id) => {
                Store::open_configured(&config, self.clock.clone())?.activation_skills(id)?
            }
            None => self.job_pin(&config, caller)?,
        };
        crate::cli::skill::skill_command(command, &config, self.clock.now(), cap, pin.as_ref())
    }

    /// What a lane's or a review job's token may read of the skills pack: its
    /// own job's pin, under every `enforce` value. `None` for any other
    /// caller, who reads the pack.
    fn job_pin(
        &self,
        config: &crate::config::Config,
        caller: &Caller,
    ) -> Result<Option<crate::skills::Pin>, CliError> {
        let name = caller.actor.name();
        if !(name.starts_with("lane:") || name.starts_with("reviewer:")) {
            return Ok(None);
        }
        // A claim's token names no job, so it reads nothing.
        let job = match &caller.token {
            Presented::Valid(token) => token.scope["job"].as_str(),
            _ => None,
        };
        let pin = match job {
            Some(job) => Store::open_configured(config, self.clock.clone())?.job_skills(job)?,
            None => None,
        };
        match pin.filter(|pin| !pin.skills.is_empty()) {
            Some(pin) => Ok(Some(pin)),
            None => Err(CliError::Service(format!(
                "{name} may not read the skills pack: its job's node names no skill"
            ))),
        }
    }

    #[allow(clippy::large_stack_frames)] // the stored-settings read grew the frame past the lint; it runs once on a big thread stack
    fn execute(
        &self,
        request: &Request,
        caller: &Caller,
        from: Option<&str>,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        if let Some(field) = names_a_path(&request.command) {
            return Err(CliError::Service(format!(
                "{field} names a path; yardd takes content only: send the text as stdin"
            )));
        }
        // What a `ci_ended` or `main:` wait needs from GitHub, before it is
        // written: whether it has happened already.
        if let Some(when) = crate::cli::awaited_trigger(&request.command) {
            let config = self.config.get();
            let store = Store::open_configured(&config, self.clock.clone())?;
            crate::conductor::check_ci_ended_add(&store, &config, when, |repo, pr| {
                let _reading = reading("service::check_ci_ended");
                Ok::<_, CliError>(self.lanes.ticket_pr_snapshot(repo, pr)?)
            })?;
            crate::conductor::check_main_green_add(&config, when, |repo, shas, counted| {
                Ok::<_, CliError>(self.lanes.main_since(repo, shas, counted)?)
            })?;
            // A hold refuses a run wait itself, without reading GitHub.
            if matches!(request.command, Command::Commitment { .. }) {
                crate::conductor::check_run_ended_add(&config, when, |repo, run| {
                    Ok::<_, CliError>(self.lanes.workflow_run(repo, run)?)
                })?;
                crate::conductor::check_release_add::<_, CliError>(
                    &store,
                    when,
                    &crate::service::LaneReleases(&*self.lanes),
                )?;
            }
        }
        match &request.command {
            Command::Token { command } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                token_command(command, caller, &store, &self.config.get())
            }
            // As the caller, never a name it typed.
            Command::Set(_) | Command::Settings => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let mut out = crate::cli::settings_command(
                    &request.command,
                    &store,
                    &self.config.get(),
                    &caller.actor.name(),
                )?;
                if matches!(request.command, Command::Settings) {
                    let hosts = self.settings()?;
                    let mut value = hosts.value;
                    value["settings"] = out.value;
                    out.value = value;
                    out.text = format!("{}\n{}", out.text.trim_end(), hosts.text);
                }
                Ok(out)
            }
            Command::Skill { command } => self.skill(command, caller),
            Command::Owner { command } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                owner_command(command, caller, &store)
            }
            Command::Push { command } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                push_command(command, caller, &store, &self.config.get())
            }
            Command::GhToken(GhTokenArgs {
                repo,
                workflows,
                read_only,
                ..
            }) => gh_token(
                &self.config.get(),
                &caller.actor,
                repo,
                *workflows,
                *read_only,
                &self.shared.tokens,
            ),
            Command::Repo {
                command: RepoCommand::Look(RepoLookArgs { repo, file }),
            } => super::repo_look::repo_look(
                &self.config.get(),
                &caller.actor.name(),
                repo,
                file.as_deref(),
                &self.shared.tokens,
            ),
            Command::Gh(args) => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                status::gh_record(&store, caller, &args.repo, &request.stdin)
            }
            Command::Run(_) => self.run_command(&request.command),
            Command::Adopt(args) => adopted(
                &self
                    .lanes
                    .adopt(args.ticket, named(&args.by)?, &args.note, args.rewritten)?,
                args.rewritten,
            ),
            Command::Park {
                command: ParkCommand::CorrectDenial { ticket },
            } => {
                let config = self.config.get();
                let store = Store::open_configured(&config, self.clock.clone())?;
                let caller_name = caller.actor.name();
                let admin = matches!(caller.actor, actor::Actor::Admin);
                let plan = store.denial_recovery(*ticket, &caller_name, admin)?;
                let rules = serde_json::to_value(config.session_log.rules())?;
                let mut found = Vec::new();
                let mut failure = None;
                for evidence in plan.tools {
                    // Claude records other failed tool calls too. Only a stored
                    // guard refusal can be a candidate for this correction;
                    // a missing or cut-away refusal fails closed below.
                    if !evidence["result"]
                        .as_str()
                        .is_some_and(crate::session_log::is_guard_refusal)
                    {
                        continue;
                    }
                    match self.lanes.recover_denial(
                        &plan.host,
                        &plan.session,
                        evidence,
                        rules.clone(),
                    ) {
                        Ok(value) => {
                            let call: crate::session_log::recover::Recovered =
                                serde_json::from_value(value)?;
                            if !found.contains(&call) {
                                found.push(call);
                            }
                        }
                        Err(error) => failure = Some(error.to_string()),
                    }
                }
                if let Some(reason) = failure {
                    return Err(CliError::Service(reason));
                }
                let call = match found.as_slice() {
                    [call] => call,
                    [] => {
                        return Err(CliError::Service(
                            "no refused call matched its stored event".into(),
                        ));
                    }
                    _ => {
                        let exact: Vec<_> = found
                            .iter()
                            .filter(|call| {
                                !plan.selector.is_empty() && call.command == plan.selector
                            })
                            .collect();
                        let selected: Vec<_> = if exact.len() == 1 {
                            exact
                        } else {
                            found
                                .iter()
                                .filter(|call| {
                                    !plan.selector.is_empty()
                                        && call.command.contains(&plan.selector)
                                })
                                .collect()
                        };
                        match selected.as_slice() {
                            [call] => *call,
                            _ => {
                                return Err(CliError::Service(
                                    "the park does not identify one refused call".into(),
                                ));
                            }
                        }
                    }
                };
                let corrected = store.correct_denial(
                    *ticket,
                    &caller_name,
                    admin,
                    plan.park,
                    &call.command,
                    call.home,
                )?;
                Ok(Output {
                    value: serde_json::to_value(corrected)?,
                    text: format!("{ticket}'s denied park was corrected from its job's transcript"),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Park {
                command: ParkCommand::Bundle { ticket, .. },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                park_bundle(&store, &*self.lanes, *ticket, &caller.actor)
            }
            Command::Import { command } => {
                let import = || {
                    let config = self.config.get();
                    let store = Store::open_configured(&config, self.clock.clone())?;
                    let github =
                        crate::base_branch::import_port(&config, command, &self.shared.tokens)?;
                    crate::cli::import_command(
                        command,
                        &store,
                        &config,
                        &github,
                        &mut request.stdin.as_bytes(),
                    )
                };
                let crate::cli::ImportCommand::Github { repo, dry_run, .. } = command;
                // A dry run writes nothing a poll could cross.
                match dry_run {
                    true => import(),
                    false => self.shared.importing(repo, import),
                }
            }
            // move.md sections 6 and 8: written through the box's clone and
            // the agents App, with what the redactor keeps out of a PR body
            // kept out of the comment too.
            // A read: the thread as Markdown, from the store alone.
            Command::Export(ExportArgs {
                topic: Some(topic), ..
            }) => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                crate::cli::export_topic(&store, *topic)
            }
            Command::Export(ExportArgs {
                command: Some(_), ..
            })
            | Command::Ticket {
                command: TicketCommand::Return(_),
            } => self.move_command(request),
            Command::Pause(_) => self.pause_command(&request.command),
            Command::Resume(_) => self.resume_command(&request.command, caller),
            Command::Caps(_) => self.caps_command(&request.command),
            Command::Status(StatusArgs {
                role: None,
                note: None,
                history: true,
                ..
            }) => self.status_history(),
            Command::Status(StatusArgs {
                role: None,
                note: None,
                ..
            }) => self.status(),
            Command::Job {
                command: JobCommand::End { .. },
            } => self.job_end(&request.command, request, caller),
            Command::Build(BuildCommand::Slot { command }) => {
                self.slot_command(command, caller, gone)
            }
            Command::Build(BuildCommand::Cache {
                command: CacheCommand::Clear { repo, host },
            }) => super::slot::clear_cache(&self.config.get(), &self.shared, repo, host.as_deref()),
            Command::Job {
                command:
                    JobCommand::Run {
                        model,
                        cwd,
                        slot,
                        output,
                        keep,
                        edit,
                        repo,
                        host,
                        base,
                        gate,
                        ..
                    },
            } => {
                if *output && !*slot {
                    return Err(CliError::Usage(
                        "yard job run --output needs --slot".to_string(),
                    ));
                }
                if host.is_some() && !*slot {
                    return Err(CliError::Usage(
                        "yard job run --host needs --slot".to_string(),
                    ));
                }
                if *keep && *edit {
                    return Err(CliError::Usage(
                        "yard job run --keep conflicts with --edit".to_string(),
                    ));
                }
                if *slot && *edit {
                    return Err(CliError::Usage(
                        "yard job run --slot conflicts with --edit".to_string(),
                    ));
                }
                if repo.is_some() && !*slot && !*edit {
                    return Err(CliError::Usage(
                        "yard job run --repo needs --slot or --edit".to_string(),
                    ));
                }
                let edit = match (edit, repo) {
                    (false, _) => None,
                    (true, Some(repo)) => Some(crate::activations::EditAsk {
                        repo: repo.clone(),
                        base: base.clone(),
                        gate: gate.clone(),
                    }),
                    (true, None) => {
                        return Err(CliError::Usage(
                            "yard job run --edit needs --repo <owner/name>".to_string(),
                        ));
                    }
                };
                self.job_run(
                    model,
                    cwd.as_deref(),
                    slot.then_some(repo.as_deref()),
                    edit.as_ref(),
                    request,
                    caller,
                )
            }
            Command::Job {
                command: JobCommand::Wait { job },
            } => self.job_wait(*job, caller, gone),
            Command::Job {
                command: JobCommand::Output { job, file },
            } => self.job_output(*job, file.as_deref(), caller),
            Command::Job {
                command: JobCommand::Kill { job },
            } => self.job_kill(*job, caller),
            Command::Job {
                command:
                    JobCommand::Stop {
                        ticket,
                        by,
                        why,
                        until,
                    },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                // What the worktree held, read before anything is stopped. A
                // ticket with no worktree has nothing to read; one whose
                // worktree cannot be read is not stopped, since the stop
                // would be recorded without what it must record.
                // A host with no connection cannot be read: its stop is judged
                // by the lease, and records no worktree (D-857-1).
                let state = match self.lanes.worktree_state(*ticket) {
                    Ok(state) => state,
                    Err(crate::conductor::ConductorError::Port(
                        crate::ports::PortError::HostDown { .. },
                    )) => None,
                    Err(error) => {
                        return Err(CliError::Service(format!(
                            "{ticket}'s worktree could not be read, so no job was stopped: {error}"
                        )));
                    }
                };
                let now = self.clock.now().0;
                let hosts: Vec<String> = self.config.get().hosts.keys().cloned().collect();
                let until = UntilArg {
                    trigger: until.as_deref(),
                    hosts: &hosts,
                };
                // No start of the ticket runs between the stop of a job and
                // its record, so a job waiting for a slot cannot slip by.
                let _fence = self.shared.starts.stop(*ticket);
                let jobs = store.unfinished_jobs(*ticket)?;
                let output = stop_jobs(&store, *ticket, by, why, until, state, &|key| {
                    super::hosts::stop_or_lease(
                        self.lanes.stop_job(*ticket, key),
                        &self.config.get(),
                        &self.shared,
                        now,
                    )
                });
                let dequeued = super::pass::dequeue_stopped(&store, &self.shared, *ticket);
                // Whatever failed, a job that did end gives its slots back.
                super::pass::free_ended(&store, &self.shared, &jobs)?;
                dequeued?;
                output
            }
            Command::Job {
                command: JobCommand::Retool { job, to, why, by },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                super::tools::retool(
                    &store,
                    &self.config.get(),
                    &self.shared.workers,
                    crate::types::JobId(*job),
                    to.as_deref(),
                    why,
                    named(by)?,
                )
            }
            Command::Job {
                command: JobCommand::Log { job, offset, .. },
            } => {
                let config = self.config.get();
                let store = Store::open_configured(&config, self.clock.clone())?;
                super::job_log::log(
                    &config,
                    &store,
                    &self.shared.workers,
                    &caller.actor,
                    *job,
                    *offset,
                )
            }
            Command::Job {
                command: JobCommand::Show { job },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                super::tools::show(&store, crate::types::JobId(*job))
            }
            Command::Backup {
                command: BackupCommand::Now,
            } => backup::now(&self.config.get(), self.clock.clone(), &self.shared),
            Command::State {
                command: StateCommand::Rebuild { ticket, .. },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let rebuilt = store.rebuild_states(*ticket)?;
                Ok(Output {
                    value: json!({ "rebuilt": rebuilt }),
                    text: match ticket {
                        Some(ticket) => format!("{ticket}: state rebuilt"),
                        None => format!("{rebuilt} tickets: state rebuilt"),
                    },
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Tools {
                command: ToolsCommand::Deploy { sha, by },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                super::tools::deploy(&store, &self.config.get(), &*self.lanes, sha, named(by)?)
            }
            Command::Deploy {
                command: crate::cli::DeployCommand::Pick { sha, repo },
            } => {
                let repo = super::deploy_pick::repo_of(&self.config.get(), repo.as_deref())?;
                let (_, github) = self.lanes.move_ports(&repo)?;
                super::deploy_pick::run(&*github, &repo, sha.as_deref())
            }
            Command::Deploy { command } => self.deploy_command(command, &caller.actor),
            Command::Review {
                command: ReviewCommand::AutoMerge,
            } => {
                let config = self.config.get();
                let repos: serde_json::Map<String, serde_json::Value> = config
                    .repos
                    .keys()
                    .map(|repo| {
                        let answer = match self.lanes.allows_auto_merge(repo) {
                            Ok(allows) => json!({"allows": allows}),
                            Err(error) => json!({"error": error.to_string()}),
                        };
                        (repo.clone(), answer)
                    })
                    .collect();
                Ok(Output {
                    value: json!({"repos": repos}),
                    text: String::new(),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Review {
                command: ReviewCommand::TrustOn,
            } => {
                if let Some(why) = self.config.get().review_trust_refusal() {
                    return Err(CliError::Service(format!("review trust-on: {why}")));
                }
                let config = self.config.get();
                let store = Store::open_configured(&config, self.clock.clone())?;
                let repos: Vec<String> = config.repos.keys().cloned().collect();
                let lanes = &self.lanes;
                let trust = crate::conductor::review_gate::trust_on(
                    &store,
                    &repos,
                    &|repo| lanes.allows_auto_merge(repo).map_err(|e| e.to_string()),
                    crate::ports::github::live::GITHUB_TIMEOUT,
                    "admin",
                )
                .map_err(|why| CliError::Service(format!("review trust-on: {why}")))?;
                Ok(Output {
                    value: json!({"at": trust.at.0, "by": trust.by}),
                    text: "review trust is on: only worker:review's review and verify \
                           records count from now on"
                        .to_string(),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Config {
                command: ConfigCommand::Reload,
            } => self.config_reload(caller),
            Command::Role {
                command:
                    crate::cli::RoleCommand::Add {
                        name,
                        model,
                        max_tokens_per_day,
                        ..
                    },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let added = super::roles_d::NewRole {
                    name,
                    charter: &request.stdin,
                    model,
                    max_tokens_per_day: *max_tokens_per_day,
                };
                super::roles_d::add(
                    &self.config,
                    &store,
                    &self.shared,
                    &caller.actor.name(),
                    &added,
                )
                .map_err(|why| CliError::Service(format!("role add {name}: {why}")))
            }
            Command::Role {
                command:
                    crate::cli::RoleCommand::Host {
                        role,
                        host,
                        subject,
                    },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let (value, text) = super::role_hosts::choose(
                    &store,
                    &caller.actor,
                    role,
                    subject.as_deref(),
                    host,
                )
                .map_err(|why| CliError::Service(format!("role host {role}: {why}")))?;
                Ok(Output {
                    value,
                    text,
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Role {
                command:
                    crate::cli::RoleCommand::Move {
                        role,
                        subject,
                        host,
                        abandon_lost,
                        confirm,
                    },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let ask = super::role_hosts::Ask {
                    subject,
                    host,
                    abandon_lost: *abandon_lost,
                    confirm: *confirm,
                };
                let (value, text) =
                    super::role_hosts::move_thread(&store, &caller.actor, role, &ask)
                        .map_err(|why| CliError::Service(format!("role move {role}: {why}")))?;
                Ok(Output {
                    value,
                    text,
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Role {
                command: crate::cli::RoleCommand::Remove { name },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                super::roles_d::remove(
                    &self.config,
                    &store,
                    &self.shared,
                    &caller.actor.name(),
                    name,
                )
                .map_err(|why| CliError::Service(format!("role remove {name}: {why}")))
            }
            Command::Host {
                command: HostCommand::Forget { .. },
            } => self.host_forget(&request.command),
            Command::Host {
                command: HostCommand::Resume { host, step, by },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                crate::cli::host_resume(&store, host, step, by.as_deref().unwrap_or("admin"))
            }
            Command::Host {
                command:
                    command @ (HostCommand::Rent { .. }
                    | HostCommand::Sleep { .. }
                    | HostCommand::Delete { .. }
                    | HostCommand::List),
            } => self.rented_host(command),
            Command::Restart {
                command: RestartCommand::Role { role },
            } => {
                if !self.config.get().role_names().contains(&role.as_str()) {
                    return Err(CliError::Service(format!("no role is named {role}")));
                }
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                let text = format!("Restarting {role}");
                let count = store.joined(|| {
                    let count = store.restart_role_activations(role)?;
                    if count != 0 {
                        store.action_post(&caller.actor.name(), None, &text)?;
                    }
                    Ok::<_, StoreError>(count)
                })?;
                if count == 0 {
                    return Err(CliError::Service(format!("{role} has nothing running")));
                }
                Ok(Output {
                    value: json!({"ok": true, "text": text}),
                    text,
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                })
            }
            Command::Restart {
                command: RestartCommand::Workers,
            } => self.restart_workers(&request.command, caller),
            Command::Lane {
                command: LaneCommand::Stop { ticket, by, why },
            } => self.stop_lane(*ticket, named(by)?, why),
            Command::Ticket {
                command:
                    TicketCommand::Mark(crate::cli::MarkArgs {
                        args,
                        clear,
                        from_branch,
                        all,
                        by,
                    }),
            } => {
                let by = named(by)?;
                match (args.as_slice(), all) {
                    ([mark], Some(repo)) => self.clear_not_harness_all(mark, repo, by),
                    ([_], None) => Err(CliError::Usage(
                        "give the ticket, then the mark; --all <repo> takes the mark alone"
                            .to_string(),
                    )),
                    ([ticket, mark], None) => {
                        let id = crate::cli::parse_ticket(ticket)
                            .map_err(|error| CliError::Usage(error.to_string()))?;
                        match mark.strip_prefix("not-harness:") {
                            Some(harness) => self.mark_not_harness(id, harness, *clear, by),
                            None if mark == "run" => self.mark_run(id, *clear, by),
                            None => self.mark(id, mark, *clear, *from_branch, by),
                        }
                    }
                    _ => Err(CliError::Usage(
                        "--all <repo> takes the mark alone, with no ticket".to_string(),
                    )),
                }
            }
            Command::Ticket {
                command: TicketCommand::Show(_),
            } => self.ticket_show(&request.command, request),
            Command::Wait(_) => self.wait_command(&request.command, caller, from, gone),
            command @ Command::Ticket {
                command: TicketCommand::Place(place),
            } => self.place(command, place.ticket, request, caller),
            command => self.execute_on_store(command, request, caller),
        }
    }
}

/// The store's facts for [`authz::authorize`], read when a row asks: most
/// rows ask for none, and then the store is not opened.
struct StoreFacts<'a>(&'a Server);

impl StoreFacts<'_> {
    fn store(&self) -> Result<Store, StoreError> {
        Store::open_configured(&self.0.config.get(), self.0.clock.clone())
    }
}

impl Facts for StoreFacts<'_> {
    fn holder(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Facts::holder(&self.store()?, ticket)
    }

    fn last_park(&self, ticket: TicketId) -> Result<Option<ParkReason>, StoreError> {
        self.store()?.last_park(ticket)
    }

    fn merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.store()?.merged(ticket)
    }

    fn repo(&self, ticket: TicketId) -> Result<String, StoreError> {
        Facts::repo(&self.store()?, ticket)
    }

    fn review_grant(
        &self,
        repo: &str,
        job: Option<&str>,
    ) -> Result<Result<(), String>, StoreError> {
        self.store()?.review_grant(repo, job)
    }

    fn commitment_role(&self, id: i64) -> Result<String, StoreError> {
        self.store()?.commitment_role(id)
    }

    fn lesson_role(&self, id: i64) -> Result<String, StoreError> {
        self.store()?.lesson_role(id)
    }
}

/// Counts a `yard wait` in progress, for as long as it is held.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn begin(count: &'a AtomicUsize) -> Waiting<'a> {
        count.fetch_add(1, Ordering::SeqCst);
        Waiting(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether the client of a connection has hung up. A client sends its one
/// request and nothing after it, so a read that finds nothing yet means it is
/// still there and end of file means it has gone.
/// Write all of `bytes` by `until`, each write waiting only for the time
/// left, so a peer that reads slowly or not at all cannot hold the thread.
fn write_by(stream: &UnixStream, mut bytes: &[u8], until: Instant) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_write_timeout(Some(left))?;
        match (&mut &*stream).write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn peer_closed(stream: &UnixStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let mut byte = [0_u8; 1];
    let closed = match (&*stream).read(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
    };
    let _ = stream.set_nonblocking(false);
    closed
}

#[cfg(test)]
mod access_only_tests;
#[cfg(test)]
mod bound_token_tests;
#[cfg(test)]
mod denial_recovery_tests;
#[cfg(test)]
mod deploy_gate_tests;
#[cfg(test)]
mod deploy_start_tests;
#[cfg(test)]
mod deploy_tests;
#[cfg(test)]
mod job_log_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod merge_hold_until_tests;
#[cfg(test)]
mod output_tests;
#[cfg(test)]
mod own_stop_tests;
#[cfg(test)]
mod park_until_tests;
#[cfg(test)]
mod post_edit_tests;
#[cfg(test)]
mod rented_host_tests;
#[cfg(test)]
mod reserve_tests;
#[cfg(test)]
mod share_tests;
#[cfg(test)]
mod slot_host_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod stop_slot_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod wip_tests;
