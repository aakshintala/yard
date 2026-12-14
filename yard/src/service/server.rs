//! The CLI's socket. One request per connection: a JSON line holding the
//! parsed command and its stdin, answered by one JSON line.
//!
//! A request is at most [`MAX_REQUEST`] bytes and must arrive within
//! [`REQUEST_TIMEOUT`]. At most [`MAX_CONNECTIONS`] connections are open at
//! once, a `wait` or `run` in progress among them; one over the cap gets an
//! error answer and is closed.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::actor::{self, Caller, Presented};
use super::authz::{self, Facts};
use super::lines::{Deadline, read_line_max};
use super::owner::{owner_command, push_command};
use super::tokens::token_command;
use super::{Lanes, Shared, holder};
use crate::cli::{
    ActivationCommand, BuildCommand, CacheCommand, CliError, Command, CommitmentCommand,
    ConfigCommand, DecisionCommand, DiagnoseCommand, HostCommand, ImportCommand, JobCommand,
    LaneCommand, LessonCommand, Output, Pace, ParkCommand, RestartCommand, ReviewCommand,
    SessionCommand, SlotCommand, TicketCommand, ToolsCommand, TopicCommand, WorkCommand, adopted,
    execute_store_on, named, outcome, record_lane_stop, set_by, stop_jobs, stop_why,
    variant_args::*, wait_output,
};
use crate::conductor::ParkReason;
use crate::config::{Config, Enforce};
use crate::dispatcher::{self, admit, host_lanes, parked, pass};
use crate::ports::clock::Clock;
use crate::ports::github::live::{GhToken, TokenCache};
use crate::ports::github::redact::{Redacting, Redactor};
use crate::store::{Store, StoreError, TicketState};
use crate::types::TicketId;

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
    Error(String),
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
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                eprintln!("yardd: refused a connection: {MAX_CONNECTIONS} are open");
                // A short line into a fresh socket's buffer does not block.
                let busy = Response::Error(format!(
                    "yardd has {MAX_CONNECTIONS} connections open; try again"
                ));
                let _ = serde_json::to_writer(&mut stream, &busy);
                let _ = stream.write_all(b"\n");
                continue;
            }
            let (server, open) = (server.clone(), open.clone());
            std::thread::spawn(move || {
                server.connection(stream);
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn connection(&self, stream: UnixStream) {
        let deadline = Deadline {
            stream: &stream,
            until: Some(Instant::now() + self.request_timeout),
        };
        let read = read_line_max(&mut BufReader::new(deadline), MAX_REQUEST);
        let response = match read {
            Ok(line) => match (
                serde_json::from_str::<Request>(&line),
                actor::peer_uid(&stream),
            ) {
                (Ok(request), Ok(peer)) => {
                    self.respond(&request, peer, &mut || peer_closed(&stream))
                }
                (Err(error), _) => Response::Error(format!("bad request: {error}")),
                (_, Err(error)) => Response::Error(format!("the peer's uid: {error}")),
            },
            Err(error) => Response::Error(format!("reading the request: {error}")),
        };
        let mut answer = serde_json::to_vec(&response).unwrap_or_default();
        answer.push(b'\n');
        let _ = write_by(&stream, &answer, Instant::now() + self.response_timeout);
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
        if let Some(released) = self.release(request, request.token.as_deref()) {
            return released;
        }
        let caller = self.caller(request, peer);
        self.respond_as(request, caller, None, gone)
    }

    /// Answer `POST /v1/command`: `request` carries no token, `bearer` is
    /// the `Authorization: Bearer` token, and `from` the peer's address.
    /// Only a live lane or worker token is accepted, whatever `enforce`
    /// says; anything else is `unauthorized`, with no detail about which.
    /// The flag is whether the token was accepted.
    ///
    /// `gone` tells a waiting command to stop once its client has left.
    pub fn answer_bearer(
        &self,
        request: &Request,
        bearer: &str,
        from: &str,
        gone: &mut dyn FnMut() -> bool,
    ) -> (bool, Response) {
        if let Some(released) = self.release(request, Some(bearer)) {
            return (true, released);
        }
        let caller = self.authenticating(bearer, || {
            Store::open_configured(&self.config.get(), self.clock.clone())
                .and_then(|store| actor::resolve_bearer(&store, bearer, from))
        });
        let caller = match caller {
            Ok(Some(caller)) => caller,
            Ok(None) => return (false, Response::Error("unauthorized".to_string())),
            Err(error) => return (true, Response::Error(error.to_string())),
        };
        let word = command_word(&request.command);
        eprintln!(
            "yardd: {word} from {} over the network",
            caller.actor.name()
        );
        (true, self.respond_as(request, Ok(caller), Some(from), gone))
    }

    /// `from` is the network peer's address; `None` for the socket.
    fn respond_as(
        &self,
        request: &Request,
        caller: Result<Caller, CliError>,
        from: Option<&str>,
        gone: &mut dyn FnMut() -> bool,
    ) -> Response {
        // The activation whose token sent the command: a refusal is
        // recorded against it (roles.md section 4).
        let activation = match &caller {
            Ok(Caller {
                token: Presented::Valid(token),
                ..
            }) => token.activation_id,
            _ => None,
        };
        let result = caller.and_then(|caller| {
            refuse_reserved(&request.command)?;
            if let Err(refusal) = self.admit(&request.command, &caller) {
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
            set_by(&mut request.command, &caller.actor.name(), files && !typed);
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
        match result {
            Ok(output) => Response::Ok(output),
            Err(error) => {
                let error = error.to_string();
                if let Some(activation) = activation {
                    let recorded = Store::open_configured(&self.config.get(), self.clock.clone())
                        .and_then(|store| {
                            store.record_refusal(
                                activation,
                                &command_words(&request.command),
                                &error,
                            )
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
            command: SlotCommand::Free { key, peak_mem_mb },
        }) = &request.command
        else {
            return None;
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone()).ok()?;
        let row = store.token_by_hash(&actor::hash(token?)).ok()??;
        let lane = match (actor::Kind::of(&row.identity), row.claim_gen) {
            (Some(actor::Kind::Lane), Some(_)) => row.ticket?,
            _ => return None,
        };
        eprintln!("yardd: slot free from lane:{lane}");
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
                Err(error) => Response::Error(error.to_string()),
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
    fn admit(&self, command: &Command, caller: &Caller) -> Result<(), CliError> {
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
        if on
            && let Presented::Valid(token) = &caller.token
            && let Some(activation) = token.activation_id
        {
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
            let row = store.activation(activation)?;
            if row.subject == "improve"
                && let Some(refusal) = crate::improve::refusal(&store, &name, command)
            {
                return Err(CliError::Service(refusal));
            }
            // A `standup` activation's token permits a reply in its topic,
            // and the chair's the ledger, the summary and the close.
            if row.subject != "improve"
                && let Some(standup) = row.standup
                && let Some(refusal) = crate::standup::refusal(&store, &name, standup, command)
            {
                return Err(CliError::Service(refusal));
            }
        }
        // A reviewer job's token ends its own job and does nothing else,
        // under every `enforce` value (`docs/design/pipeline.md`, section 2).
        if name.starts_with("reviewer:") && !authz::ends_a_job(command) {
            return Err(CliError::Service(format!(
                "{name} may not run anything but `yard job end`: a reviewer job's token \
                 ends its own job only"
            )));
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
                .map(|claimed| {
                    authz::Refusal(format!(
                        "{word} names {claimed} but the caller is {name}: leave the name out"
                    ))
                }),
        ];
        for refusal in refusals.into_iter().flatten() {
            if on || authz::always_applied(command) {
                return Err(CliError::Service(refusal.to_string()));
            }
            eprintln!("yardd: not enforced: {word} from {name}: {refusal}");
        }
        Ok(())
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
            Command::Run(_) => self.run_command(&request.command),
            Command::Adopt(args) => adopted(
                &self
                    .lanes
                    .adopt(args.ticket, named(&args.by)?, &args.note, args.rewritten)?,
                args.rewritten,
            ),
            Command::Park {
                command: ParkCommand::Bundle { ticket, .. },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                park_bundle(&store, &*self.lanes, *ticket, &caller.actor)
            }
            Command::Import { command } => {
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
            Command::Status(StatusArgs { role: None, .. }) => self.status(),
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
                command: JobCommand::Run { model, cwd, .. },
            } => self.job_run(model, cwd.as_deref(), request, caller),
            Command::Job {
                command: JobCommand::Wait { job },
            } => self.job_wait(*job, caller, gone),
            Command::Job {
                command: JobCommand::Stop { ticket, by, why },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                // What the worktree held, read before anything is stopped. A
                // ticket with no worktree has nothing to read; one whose
                // worktree cannot be read is not stopped, since the stop
                // would be recorded without what it must record.
                let state = self.lanes.worktree_state(*ticket).map_err(|error| {
                    CliError::Service(format!(
                        "{ticket}'s worktree could not be read, so no job was stopped: {error}"
                    ))
                })?;
                stop_jobs(&store, *ticket, by, why, state, &|key| {
                    self.lanes.stop_job(*ticket, key)
                })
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
                command: JobCommand::Show { job },
            } => {
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                super::tools::show(&store, crate::types::JobId(*job))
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
            Command::Restart {
                command: RestartCommand::Role { role },
            } => {
                if !self.config.get().role_names().contains(&role.as_str()) {
                    return Err(CliError::Service(format!("no role is named {role}")));
                }
                // debt: no role activation runs through yardd's job runner
                // until roles.md R5's runner; then this cancels the role's
                // running one. Upgrade with R5, as the console's button.
                Err(CliError::Service(format!("{role} has nothing running")))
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
            command => self.execute_on_store(command, request, caller),
        }
    }

    /// `yard export` and `ticket return`: written through the box's clone
    /// and the agents App (move.md sections 6 and 8).
    fn move_command(&self, request: &Request) -> Result<Output, CliError> {
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_held_tokens(self.shared.tokens.clone());
        let repo = match &request.command {
            Command::Ticket {
                command: TicketCommand::Return(TicketReturnArgs { ticket, .. }),
            } => store.ticket(*ticket)?.repo,
            Command::Export(ExportArgs {
                command: Some(crate::cli::ExportCommand::Github { repo, .. }),
                ..
            }) => repo.clone(),
            _ => unreachable!("matched above"),
        };
        let (git, github) = self.lanes.move_ports(&repo)?;
        let issued = |word: &str| !matches!(store.token_by_hash(&actor::hash(word)), Ok(None));
        let redactor = Redactor::from_config(&self.config.get(), Box::new(issued));
        let github = Redacting {
            github: &*github,
            redactor: &redactor,
        };
        crate::cli::move_out(&request.command, &store, &self.config.get(), &*git, &github)
    }

    /// A command the store runs, with the caller's grants and the table's
    /// guard: every command [`Self::execute`] does not run itself.
    fn execute_on_store(
        &self,
        command: &Command,
        request: &Request,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        // A claim is held to the host marks inside its own
        // transaction, as the workers say now which hosts take only
        // marked tickets.
        let mut store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_held_tokens(self.shared.tokens.clone())
            .with_only_marked(dispatcher::only_marked_hosts(
                &self.config.get(),
                &self.shared,
            ))
            .with_branch_heads(super::branch_heads(self.lanes.clone()))
            .with_caller(&caller.actor.name());
        // A lane's reads of the session log are held to the job its
        // token names (harness.md section 3).
        if let Presented::Valid(token) = &caller.token
            && let Some(job) = token.scope.get("job").and_then(|job| job.as_str())
        {
            store = store.with_caller_job(job);
        }
        // A post an activation writes names it (D-170-1, 1).
        if let Presented::Valid(token) = &caller.token
            && let Some(activation) = token.activation_id
        {
            let role = actor::role_of(&token.identity).unwrap_or(&token.identity);
            store = store.with_activation(activation, role);
        }
        // The table's answer can depend on the ticket's record and
        // claim. The write asks again inside its own transaction, so
        // a record that changed since `admit` refuses it.
        let enforced = self.config.get().identity.enforce == Enforce::On;
        let guard = || match enforced {
            true => authz::authorize(&caller.actor, command, &store, &self.config.get())
                .map_err(|refusal| refusal.to_string()),
            false => Ok(()),
        };
        let stdin = &mut request.stdin.as_bytes();
        let on_base = |repo: &str, path: &str| -> Result<bool, CliError> {
            Ok(self.lanes.exists_on_base(repo, path)?)
        };
        match command {
            // A push a role records as run is checked against the
            // commits it pushes, read on the ticket's host before
            // the write's transaction.
            Command::Unpark(crate::cli::UnparkArgs {
                ticket,
                by,
                overrides: true,
                decision,
                ran: true,
                ran_as,
                ..
            }) => {
                crate::cli::check_unpark_flags(command)?;
                // The park's recorded command names the commits a
                // push would send; for any other command there
                // are none to read.
                let events = store.events(*ticket)?;
                let read_for = crate::store::open_denied_park(&events);
                let source = read_for.and_then(|(_, command)| crate::store::pushed_source(command));
                let pushed = match source {
                    Some(source) => self
                        .lanes
                        .pushed_paths(*ticket, &source)
                        .map_err(|error| error.to_string()),
                    None => Ok(Vec::new()),
                };
                let who = (*ticket, named(by)?);
                crate::cli::unpark_override(
                    &store,
                    &self.config.get(),
                    who,
                    (decision, ran_as.as_deref(), read_for.map(|(seq, _)| seq)),
                    true,
                    &pushed,
                    &guard,
                )
            }
            // A ticket made in yard gets its issue before the
            // command returns (`docs/design/move.md`, section 5).
            Command::Ticket {
                command: TicketCommand::New(new),
            } => {
                let made =
                    execute_store_on(command, &store, &self.config.get(), stdin, &guard, &on_base)?;
                crate::cli::with_issue(&store, new, made, || {
                    self.lanes
                        .sync_issues(&new.repo, false)
                        .map_err(|error| error.to_string())
                })
            }
            _ => execute_store_on(command, &store, &self.config.get(), stdin, &guard, &on_base),
        }
    }

    fn run_command(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Run(RunArgs {
            ticket,
            host: asked,
            holder: as_holder,
        }) = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let host = &self.config.get().service.host;
        if let Some(asked) = asked
            && !self.config.get().hosts.contains_key(asked)
        {
            return Err(CliError::Service(format!(
                "host {asked} is not in yardd's [hosts]"
            )));
        }
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        // The host `admit` runs it on: the one asked for, else the
        // one it is placed on, else `[service] host`.
        let on = match asked {
            Some(asked) => asked.clone(),
            None => dispatcher::pinned(&store.events(*ticket)?, &self.config.get())
                .unwrap_or_else(|| host.clone()),
        };
        if as_holder
            .as_ref()
            .is_some_and(|as_holder| *as_holder != holder(&on))
        {
            return Err(CliError::Service(format!(
                "yardd runs passes on {on} as {}; use another holder with --direct",
                holder(&on)
            )));
        }
        let on = admit(
            &store,
            &self.config.get(),
            &*self.lanes,
            &self.shared,
            *ticket,
            asked.as_deref(),
            &mut Default::default(),
        )?
        .map_err(|reason| CliError::Service(format!("{ticket} not run: {reason}")))?;
        // Let in: the wait its last pass ended in is over, as on a
        // tick (worker.md section 6b).
        let row = dispatcher::admitted_row(&store, *ticket, &on)?;
        dispatcher::write_wait(&store, *ticket, row.as_ref())?;
        drop(store);
        let report = pass(
            &*self.lanes,
            &self.shared,
            &self.clock,
            &self.config.get(),
            *ticket,
        )?;
        outcome(&report)
    }

    fn pause_command(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Pause(PauseArgs { reason, by }) = command else {
            return Err(crate::cli::not_this_command(command));
        };
        let reason = super::pause_reason(reason.as_deref()).map_err(CliError::Usage)?;
        let actor = by.clone().unwrap_or_else(|| "admin".to_string());
        // The lock is held from the check to the change, as the
        // console's button holds it: a pause that changes nothing
        // writes no post.
        let mut state = self.shared.lock();
        // Whose pause it is stays theirs: a second `pause` from
        // another name would otherwise take it over, and a bare
        // `resume` then lifts what the owner or another role set.
        if state.paused
            && let Some(holder) = state.paused_by.as_deref().filter(|by| *by != actor)
        {
            return Err(CliError::Service(format!(
                "launching is already paused by {holder}: `yard resume --why <text>` \
                 lifts a role's pause first, and only the owner lifts the owner's"
            )));
        }
        let same = state.paused
            && state.pause_reason == reason
            && state.paused_by.as_deref() == Some(actor.as_str());
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_held_tokens(self.shared.tokens.clone());
        let line = super::pause_line(reason.as_deref());
        // The post and the stored pause commit together; memory
        // follows once they have.
        state.pause_stored(
            &store,
            actor,
            reason,
            self.clock.now(),
            (!same).then_some(line.as_str()),
        )?;
        drop(state);
        self.status()
    }

    fn resume_command(&self, command: &Command, caller: &Caller) -> Result<Output, CliError> {
        let Command::Resume(ResumeArgs { why }) = command else {
            return Err(crate::cli::not_this_command(command));
        };
        let name = caller.actor.name();
        let role = matches!(&caller.actor, actor::Actor::Identity(identity)
            if actor::role_of(identity).is_some());
        let why = why.as_deref().map(str::trim).filter(|why| !why.is_empty());
        // The check and the change under one lock, as for a pause.
        let mut state = self.shared.lock();
        if state.paused {
            let paused_by = state.paused_by.clone().unwrap_or_default();
            let line = resume_line(&name, &paused_by, role, why)?;
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
            // The posts and the cleared pause commit together; memory
            // follows once they have.
            store.joined(|| {
                store.action_post(&name, None, &line)?;
                if paused_by != name && self.config.get().role_names().contains(&paused_by.as_str())
                {
                    store.new_post(&crate::store::NewPost {
                        sender: name.clone(),
                        addressee: Some(paused_by.clone()),
                        kind: crate::store::PostKind::Report,
                        ticket: None,
                        reply_to: None,
                        body: format!(
                            "{name} resumed the launching you paused: {}",
                            why.unwrap_or_default()
                        ),
                    })?;
                }
                store.clear_pause()
            })?;
        }
        state.resume();
        drop(state);
        self.status()
    }

    fn caps_command(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Caps(CapsArgs {
            host: on,
            lanes,
            builds,
            jobs,
        }) = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let config = self.config.get();
        let Some(configured) = config.hosts.get(on) else {
            return Err(CliError::Service(format!(
                "host {on} is not in yardd's [hosts]"
            )));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let set = store.caps(on)?.unwrap_or(crate::store::Caps {
            lanes: configured.lanes,
            builds: configured.builds,
        });
        let asked = crate::store::Caps {
            lanes: lanes.unwrap_or(set.lanes),
            builds: builds.unwrap_or(set.builds),
        };
        // Only what the role set is stored: `--jobs` alone leaves the
        // host's configured lanes and builds as they are, so a later
        // change to them in the config still takes effect.
        store.joined(|| {
            if lanes.is_some() || builds.is_some() {
                store.set_caps(on, asked)?;
            }
            match jobs {
                Some(jobs) => store.set_job_cap(on, *jobs),
                None => Ok(()),
            }
        })?;
        let effective = dispatcher::apply_caps(&store, &self.config.get(), &self.shared, on)?;
        let job_caps = dispatcher::job_caps(
            &store,
            &self.config.get(),
            &self.shared,
            on,
            effective.lanes,
        )?;
        let count = |cap: Option<u32>| cap.map_or("none".to_string(), |cap| cap.to_string());
        let mut text = format!(
            "{on}: lanes {}, builds {}, jobs {}",
            asked.lanes,
            asked.builds,
            count(job_caps.asked)
        );
        if effective != asked || job_caps.cap != job_caps.asked {
            text.push_str(&format!(
                "; in effect lanes {}, builds {}, jobs {}: the host's ceiling",
                effective.lanes,
                effective.builds,
                count(job_caps.cap)
            ));
        }
        let value = json!({
            "host": on,
            "asked": { "lanes": asked.lanes, "builds": asked.builds, "jobs": job_caps.asked },
            "effective": { "lanes": effective.lanes, "builds": effective.builds, "jobs": job_caps.cap },
        });
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// [`Self::execute`]'s `build slot` arm, in its own frame (t-470).
    fn slot_command(
        &self,
        command: &SlotCommand,
        caller: &Caller,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        let name = caller.actor.name();
        let Some(lane) = name.strip_prefix("lane:").and_then(|t| t.parse().ok()) else {
            return Err(CliError::Service(format!(
                "{name} may not take a build slot: only a lane does"
            )));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        match command {
            SlotCommand::Take { job } => super::slot::take(
                &self.config.get(),
                &store,
                &self.shared,
                lane,
                job,
                super::slot::TAKE_WAIT,
                gone,
            ),
            SlotCommand::Claim { key, pid } => {
                super::slot::claim(&self.config.get(), &store, &self.shared, lane, key, *pid)
            }
            SlotCommand::Free { key, peak_mem_mb } => super::slot::free(
                &self.config.get(),
                &store,
                &self.shared,
                lane,
                key,
                *peak_mem_mb,
            ),
            SlotCommand::Run { .. } => Err(CliError::Usage(
                "slot run runs on the caller's side, not in yardd".to_string(),
            )),
        }
    }

    /// [`Self::execute`]'s `job run` arm, in its own frame (t-470).
    fn job_run(
        &self,
        model: &str,
        cwd: Option<&std::path::Path>,
        request: &Request,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let mut store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_caller(&caller.actor.name());
        // Only the activation behind the token starts one: a lane's
        // token, and a role's of no activation, carry none.
        if let Presented::Valid(token) = &caller.token
            && let Some(activation) = token.activation_id
        {
            let role = actor::role_of(&token.identity).unwrap_or(&token.identity);
            store = store.with_activation(activation, role);
        }
        let jobs = self
            .lanes
            .activation_jobs()
            .map_err(|error| CliError::Service(error.to_string()))?;
        let helper = crate::activations::run_helper(
            &store,
            &self.config.get(),
            &*jobs,
            model,
            &request.stdin,
            cwd,
        )
        .map_err(CliError::Service)?;
        Ok(Output {
            value: serde_json::to_value(&helper)?,
            text: helper.id.0.to_string(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// [`Self::execute`]'s `job wait` arm, in its own frame (t-470).
    fn job_wait(
        &self,
        job: i64,
        caller: &Caller,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        let name = caller.actor.name();
        // Only an activation waits (harness.md, section 1): a role's
        // token of no activation is refused, as `job run` refuses it.
        let role = match (&caller.actor, &caller.token) {
            (actor::Actor::Identity(identity), Presented::Valid(token))
                if token.activation_id.is_some() =>
            {
                actor::role_of(identity)
            }
            _ => None,
        };
        let Some(role) = role else {
            return Err(CliError::Service(format!(
                "{name} may not wait for a helper job: only the activation of the role \
                 that started it does, with the activation's own token"
            )));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let jobs = self
            .lanes
            .activation_jobs()
            .map_err(|error| CliError::Service(error.to_string()))?;
        let helper =
            crate::activations::wait_helper(&store, &*jobs, crate::types::JobId(job), role, gone)
                .map_err(CliError::Service)?;
        crate::activations::helper_output(&helper).map_err(CliError::Service)
    }

    fn job_end(
        &self,
        command: &Command,
        request: &Request,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let Command::Job {
            command: JobCommand::End { outcome, job, .. },
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let name = caller.actor.name();
        // A lane, or a reviewer job by the token minted for it.
        let Some(lane) = name
            .strip_prefix("lane:")
            .or_else(|| name.strip_prefix("reviewer:"))
            .and_then(|t| t.parse().ok())
        else {
            return Err(CliError::Service(format!(
                "{name} may not end a job: only the lane running it does"
            )));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_held_tokens(self.shared.tokens.clone());
        // The job the caller's token was minted for, when it names one.
        let token_job = match &caller.token {
            super::actor::Presented::Valid(row) => {
                row.scope.get("job").and_then(|job| job.as_str())
            }
            _ => None,
        };
        let handoff = store.end_job_with_form(lane, token_job, job, outcome, &request.stdin)?;
        Ok(Output {
            value: serde_json::json!({
                "job": handoff.job.0,
                "handoff": handoff.id,
                "outcome": handoff.outcome,
            }),
            text: "recorded".to_string(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn config_reload(&self, caller: &Caller) -> Result<Output, CliError> {
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let changed =
            super::reload::reload(&self.config, &store, &self.shared, &caller.actor.name())
                .map_err(|why| CliError::Service(format!("config reload: {why}")))?;
        Ok(Output {
            text: super::reload::reloaded_text(&changed),
            value: json!({ "changed": changed }),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn host_forget(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Host {
            command: HostCommand::Forget { host, by },
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let by = by.as_deref().unwrap_or("admin");
        let now = crate::ports::job_runner::remote::now_ms();
        let parked = super::hosts::forget(&store, &self.config.get(), &self.shared, host, by, now)
            .map_err(|reason| CliError::Service(format!("host forget {host}: {reason}")))?;
        let text = match parked.is_empty() {
            true => format!("{host} forgotten; no open ticket was placed on it"),
            false => parked
                .iter()
                .map(|id| format!("{id} parked: host_lost"))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        Ok(Output {
            value: serde_json::json!({"host": host, "parked": parked}),
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn restart_workers(&self, command: &Command, caller: &Caller) -> Result<Output, CliError> {
        let Command::Restart {
            command: RestartCommand::Workers,
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let (up, down) = super::workers_up(&self.config.get(), &self.shared);
        let missed = super::restart_workers(&self.shared, &up);
        let reached: Vec<String> = up
            .iter()
            .filter(|host| !missed.contains(host))
            .cloned()
            .collect();
        let text = super::restart_text(&reached, &down, &missed);
        if !reached.is_empty() {
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
            store.action_post(&caller.actor.name(), None, &text)?;
        }
        Ok(Output {
            value: json!({ "restarted": reached, "not_reached": missed, "down": down }),
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn ticket_show(&self, command: &Command, request: &Request) -> Result<Output, CliError> {
        let Command::Ticket {
            command: TicketCommand::Show(TicketShowArgs { ticket }),
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let mut output = crate::cli::execute_store(
            &request.command,
            &store,
            &self.config.get(),
            &mut request.stdin.as_bytes(),
        )?;
        // Why the last tick placed it nowhere, such as "held for
        // host <name>: down".
        if let Some((_, why)) = self.shared.lock().unplaced.get(ticket) {
            output.text += &format!("\nunplaced: {why}");
            output.value["unplaced"] = json!(why);
        }
        Ok(output)
    }

    fn wait_command(
        &self,
        command: &Command,
        caller: &Caller,
        from: Option<&str>,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        let Command::Wait(WaitArgs {
            for_name,
            after,
            timeout,
        }) = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let _waiting = Waiting::begin(&self.shared.waits);
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?
            .with_caller(&caller.actor.name());
        let pace = Pace {
            clock: self.clock.as_ref(),
            sleep: &std::thread::sleep,
        };
        // While it is open, and a minute after, `for_name` is
        // connected (parks.md section 4); from a host, it is on it.
        let addr = from.map(|from| {
            from.parse::<std::net::SocketAddr>()
                .map_or_else(|_| from.to_string(), |addr| addr.ip().to_string())
        });
        let waiter = store.waiter_opened(for_name, addr.as_deref())?;
        let output = wait_output(&store, &pace, for_name, *after, *timeout, gone);
        if let Err(error) = store.waiter_closed(waiter) {
            eprintln!("yardd: recording that a wait for {for_name} returned: {error}");
        }
        output
    }

    /// `yard ticket mark <id> host:<name>`, or `host --clear`. A mark that
    /// could never be placed is refused and nothing is written: a host not
    /// in `[hosts]`, and, for a host whose worker has said what it takes, a
    /// repo it does not list or an `outside` ticket for a host that takes
    /// only marked tickets (identities.md section 3). What is known only
    /// later is said at placement ([`dispatcher::place_ready`]). A mark for
    /// another host on a placed ticket moves it there
    /// ([`Store::move_placement`], parks.md section 3).
    fn mark(
        &self,
        id: TicketId,
        mark: &str,
        clear: bool,
        from_branch: bool,
        by: &str,
    ) -> Result<Output, CliError> {
        let host = match (mark, clear) {
            ("host", true) => None,
            (_, true) => {
                return Err(CliError::Usage(
                    "--clear removes the host mark: give `host --clear`".to_string(),
                ));
            }
            (mark, false) => match mark.strip_prefix("host:").filter(|name| !name.is_empty()) {
                Some(name) => Some(name),
                None => {
                    return Err(CliError::Usage(format!(
                        "{mark} is not a mark: give host:<name>"
                    )));
                }
            },
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let ticket = store.ticket(id)?;
        let mut moving = None;
        if let Some(host) = host {
            let refuse = |why: String| Err(CliError::Service(format!("{id} not marked: {why}")));
            if !self.config.get().hosts.contains_key(host) {
                return refuse(format!("host {host} is not in yardd's [hosts]"));
            }
            moving = dispatcher::pinned(&store.events(id)?, &self.config.get())
                .filter(|placed| placed != host);
            // A worker's repos and `only_marked` are known once it has sent
            // its `capacity`; a host in this process lists every repo.
            let heard = !self.config.get().remote(host)
                || self
                    .shared
                    .workers
                    .get(host)
                    .and_then(|connection| connection.capacity())
                    .is_some();
            if heard {
                if !dispatcher::serves(&self.config.get(), &self.shared, host, &ticket.repo) {
                    return refuse(format!("{host} does not list {}", ticket.repo));
                }
                if ticket.outside && dispatcher::only_marked(&self.config.get(), &self.shared, host)
                {
                    return refuse(format!(
                        "{host} takes only marked tickets, and {id}'s text came from outside \
                         the team"
                    ));
                }
            }
        }
        let (row, text) = match (host, moving) {
            (Some(host), Some(from)) => {
                let row = store.move_placement(id, &from, host, by, from_branch)?;
                let text = format!("{id} moved from {from} to {host} by {by}");
                (row, text)
            }
            (Some(host), None) => {
                let row = store.set_host_mark(id, Some(host), by)?;
                (row, format!("{id} marked host:{host} by {by}"))
            }
            (None, _) => {
                let row = store.set_host_mark(id, None, by)?;
                (row, format!("{id} host mark cleared by {by}"))
            }
        };
        Ok(Output {
            value: serde_json::to_value(row).map_err(StoreError::from)?,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// `yard ticket mark <id> not-harness:<name>`, or with `clear` its
    /// removal (move.md section 9). A name no model list entry carries as
    /// its `harness` is refused on a set, so a typo cannot hold a ticket.
    fn mark_not_harness(
        &self,
        id: TicketId,
        harness: &str,
        clear: bool,
        by: &str,
    ) -> Result<Output, CliError> {
        if harness.is_empty() {
            return Err(CliError::Usage(
                "not-harness: is not a mark: give not-harness:<name>".to_string(),
            ));
        }
        if !clear && !self.config.get().models.carries_harness(harness) {
            return Err(CliError::Service(format!(
                "{id} not marked: no model list entry has harness {harness}"
            )));
        }
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let row = store.set_not_harness(id, harness, clear, by)?;
        let text = match clear {
            false => format!("{id} marked not-harness:{harness} by {by}"),
            true => format!("{id} mark not-harness:{harness} cleared by {by}"),
        };
        Ok(Output {
            value: serde_json::to_value(row).map_err(StoreError::from)?,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// `yard ticket mark <id> run`, or with `clear` its removal (parks.md,
    /// "Tickets no lane works"). Held under the ticket's start fence, as the
    /// console's Stop is, so no job start already past its read of the
    /// record races the mark.
    fn mark_run(&self, id: TicketId, clear: bool, by: &str) -> Result<Output, CliError> {
        let _fence = self.shared.starts.stop(id);
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let row = store.set_run_mark(id, clear, by)?;
        let text = match clear {
            false => format!("{id} marked run by {by}: roles work it by hand, no lane"),
            true => format!("{id} mark run cleared by {by}"),
        };
        Ok(Output {
            value: serde_json::to_value(row).map_err(StoreError::from)?,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// `yard ticket mark --clear not-harness:<name> --all <repo>`: the mark
    /// removed from every ticket of the repo (move.md section 9).
    fn clear_not_harness_all(&self, mark: &str, repo: &str, by: &str) -> Result<Output, CliError> {
        let Some(harness) = mark
            .strip_prefix("not-harness:")
            .filter(|name| !name.is_empty())
        else {
            return Err(CliError::Usage(format!(
                "--all clears a not-harness:<name> mark only, not {mark}"
            )));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let cleared = store.clear_not_harness_all(repo, harness, by)?;
        let names: Vec<String> = cleared.iter().map(ToString::to_string).collect();
        let text = match names.is_empty() {
            true => format!("no ticket of {repo} is marked not-harness:{harness}"),
            false => format!(
                "mark not-harness:{harness} cleared by {by} from {}",
                names.join(", ")
            ),
        };
        Ok(Output {
            value: serde_json::json!({ "repo": repo, "not_harness": harness, "cleared": names }),
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// `yard lane stop`: the console's stop-lane press for a caller that
    /// holds no passkey. Parks a claimed, unparked ticket `stopped`, under
    /// the same fence, then cancels its running jobs through the job runner.
    /// A ticket waiting on CI can be stopped.
    fn stop_lane(&self, id: TicketId, by: &str, why: &str) -> Result<Output, CliError> {
        let why = stop_why(why)?;
        // Held from before the park until the scan below is done: a job
        // start already past its read of the record has its job started
        // first, and one after reads the park and starts nothing.
        let fence = self.shared.starts.stop(id);
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        if store.ticket(id)?.state == TicketState::Closed {
            return Err(CliError::Service(format!("{id} is closed")));
        }
        if !store.is_claimed(id)? {
            return Err(CliError::Service(format!("{id} is not running")));
        }
        if store.parks()?.iter().any(|park| park.ticket == id) {
            return Err(CliError::Service(format!("{id} is already parked")));
        }
        // What the worktree held, read before anything is stopped, as for
        // `yard job stop`: a worktree that cannot be read stops nothing.
        let state = self.lanes.worktree_state(id).map_err(|error| {
            CliError::Service(format!(
                "{id}'s worktree could not be read, so nothing was stopped: {error}"
            ))
        })?;
        let (_, warning) = record_lane_stop(&store, id, by, why, state.as_ref())?;
        dispatcher::park_stopped(
            &store,
            id,
            by,
            format!("{by} stopped the lane with `yard lane stop`: {why}"),
        )?;
        let stopped = self.lanes.stop_jobs(id, None, &self.shared);
        let pending = {
            let mut state = self.shared.lock();
            dispatcher::note_stop(&mut state, id, &stopped);
            state.unstopped.values().any(|ticket| *ticket == id)
        };
        drop(fence);
        store.action_post(by, Some(id), &format!("Stopped {id}"))?;
        let mut text = format!("Stopped {id}; it is parked");
        if stopped.is_err() || pending {
            text.push_str(". Its job did not stop yet, and yardd tries again");
        }
        Ok(Output {
            value: json!({ "ticket": id.to_string(), "parked": "stopped", "job_pending": pending }),
            text,
            code: 0,
            raw: false,
            notes: warning.into_iter().collect(),
        })
    }

    fn status(&self) -> Result<Output, CliError> {
        let (value, text) = status(&self.config.get(), &self.clock, &self.shared)?;
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn settings(&self) -> Result<Output, CliError> {
        let (value, text) = settings(&self.config.get(), &self.shared);
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }
}

/// `yard gh-token`: a 1-hour token of the agents App for `repo` alone, with
/// the permissions [`authz::gh_token_permissions`] gives `actor`, with
/// `workflows` added when asked and `actor` holds the grant. Its
/// GitHub calls are logged with the actor, and the request itself writes one
/// `github_calls` row with the actor, the repo and how it ended, refused or
/// not. A token whose row cannot be written is withheld. The text is the
/// bare token; the value is `{token, expires_at}`.
pub fn gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    workflows: bool,
    read_only: bool,
    tokens: &TokenCache,
) -> Result<Output, CliError> {
    let result = issue_gh_token(config, actor, repo, workflows, read_only, tokens);
    let outcome = match &result {
        Ok(_) => "granted",
        Err((outcome, _)) => outcome,
    };
    record_gh_token(config, actor, repo, outcome)?;
    let issued = result.map_err(|(_, error)| error)?;
    Ok(Output {
        value: serde_json::to_value(&issued)?,
        text: issued.token,
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// The one `github_calls` row a `gh-token` request leaves.
fn record_gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    outcome: &str,
) -> Result<(), CliError> {
    let store = Store::open_configured(config, Arc::new(crate::ports::clock::SystemClock))?;
    store.record_github_call(&crate::store::GithubCall {
        app: "agents".to_string(),
        method: "gh-token".to_string(),
        route: repo.to_string(),
        status: None,
        remaining: None,
        ticket: None,
        actor: Some(actor.name()),
        outcome: Some(outcome.to_string()),
    })?;
    Ok(())
}

/// The token [`gh_token`] hands out, or the outcome its row records and the
/// error: `unconfigured`, `refused` or `github_error`.
// `PortError::Unavailable` now carries `HeldBy` (worker.md 6b), which grows
// `CliError` to just under the lint's limit; the outcome word tips it over.
#[allow(clippy::result_large_err)]
fn issue_gh_token(
    config: &Config,
    actor: &actor::Actor,
    repo: &str,
    workflows: bool,
    read_only: bool,
    tokens: &TokenCache,
) -> Result<GhToken, (&'static str, CliError)> {
    let name = actor.name();
    let Some(served) = config.repos.get(repo) else {
        let error = CliError::Service(format!("{repo} is not a repo yard serves"));
        return Err(("unconfigured", error));
    };
    let permissions =
        authz::gh_token_permissions(actor, workflows, read_only, config).ok_or_else(|| {
            let error = CliError::Service(format!("{name} may not get a GitHub token"));
            ("refused", error)
        })?;
    let github_error = |error: CliError| ("github_error", error);
    let github = crate::cli::live_github(config, &served.base_branch, tokens)
        .map_err(|error| github_error(error.into()))?
        .with_actor(name);
    github
        .scoped_token(repo, &permissions)
        .map_err(|error| github_error(CliError::Service(error.to_string())))
}

/// The `RUST_TEST_THREADS` each model job on `name` gets (worker.md section
/// 6c; 0 is none): the config's for a host in this process, the worker's as
/// its `capacity` gave it for any other, `None` before that or from an
/// older worker.
fn test_threads_of(config: &Config, shared: &Shared, name: &str) -> Option<u32> {
    if name != crate::store::REVIEW_WORKER && !config.remote(name) {
        return Some(crate::config::Host::test_threads_of(config, name));
    }
    shared
        .workers
        .get(name)
        .and_then(|connection| connection.capacity())
        .and_then(|capacity| capacity.test_threads)
}

/// The `yard settings` payload and its text: per host in the config's
/// order, then the review worker while it is connected, whether it runs in
/// `yardd` or is connected, its worker's version and ceilings as its
/// `register` and latest `capacity` gave them, and its `test_threads`
/// (`docs/design/settings.md`, "Worker files"). A worker not connected has
/// no version or ceilings to show.
pub fn settings(config: &Config, shared: &Shared) -> (Value, String) {
    let count = |n: Option<u32>| n.map_or("none".to_string(), |n| n.to_string());
    let mut hosts = Vec::new();
    let mut lines = Vec::new();
    let review = crate::store::REVIEW_WORKER;
    let names = config
        .host_order()
        .into_iter()
        .map(String::as_str)
        .chain(shared.workers.get(review).map(|_| review));
    for name in names {
        let test_threads = test_threads_of(config, shared, name);
        let threads = test_threads.map_or("unknown".to_string(), |n| n.to_string());
        if name != review && !config.remote(name) {
            hosts.push(json!({
                "name": name,
                "in_process": true,
                "connected": true,
                "version": crate::worker::protocol::VERSION,
                "test_threads": test_threads,
            }));
            lines.push(format!(
                "host {name}: runs in yardd, version {}; test_threads {threads}",
                crate::worker::protocol::VERSION
            ));
            continue;
        }
        let Some(connection) = shared.workers.get(name) else {
            hosts.push(json!({
                "name": name,
                "in_process": false,
                "connected": false,
                "test_threads": test_threads,
            }));
            lines.push(format!(
                "host {name}: not connected; test_threads {threads}"
            ));
            continue;
        };
        let version = connection.version();
        let capacity = connection.capacity();
        let ceilings = capacity
            .as_ref()
            .map(|c| json!({"lanes": c.lanes, "builds": c.builds, "jobs": c.jobs}));
        hosts.push(json!({
            "name": name,
            "in_process": false,
            "connected": true,
            "version": version,
            "ceilings": ceilings,
            "test_threads": test_threads,
        }));
        let ceilings = match &capacity {
            Some(c) => format!(
                "ceilings lanes {}, builds {}, jobs {}",
                count(c.lanes),
                count(c.builds),
                count(c.jobs)
            ),
            None => "ceilings not yet sent".to_string(),
        };
        lines.push(format!(
            "host {name}: connected, worker version {}; {ceilings}; test_threads {threads}",
            version.as_deref().unwrap_or("unknown"),
        ));
    }
    (json!({"hosts": hosts}), lines.join("\n"))
}

/// The build and protocol a host's worker runs (t-719): yardd's own for a
/// host inside it; for a worker host, what its last `register` in this run
/// named, with why yardd refused it, if it did. `None` before any.
fn worker_of(
    shared: &Shared,
    name: &str,
    in_process: bool,
) -> Option<crate::ports::job_runner::remote::WorkerSent> {
    use crate::worker::protocol::{BUILD, PROTOCOL, VERSION};
    match in_process {
        true => Some(crate::ports::job_runner::remote::WorkerSent {
            version: VERSION.to_string(),
            build: Some(BUILD.to_string()),
            protocol: Some(PROTOCOL),
            ..Default::default()
        }),
        false => shared.workers.sent(name),
    }
}

fn worker_json(worker: &Option<crate::ports::job_runner::remote::WorkerSent>) -> Value {
    worker.as_ref().map_or(Value::Null, |sent| {
        json!({
            "version": sent.version,
            "build": sent.build,
            "protocol": sent.protocol,
            "refused": sent.refused,
        })
    })
}

/// `; worker build <b> protocol <n>`, and `; refused: <why>` after it.
fn worker_line(worker: &Option<crate::ports::job_runner::remote::WorkerSent>) -> String {
    let Some(sent) = worker else {
        return "; worker build unknown".to_string();
    };
    let mut line = format!(
        "; worker build {} protocol {}",
        sent.build.as_deref().unwrap_or("unknown"),
        sent.protocol
            .map_or("unknown".to_string(), |n| n.to_string())
    );
    if let Some(why) = &sent.refused {
        line.push_str(&format!("; refused: {why}"));
    }
    line
}

/// The `yard status` payload and its text: launching, red mains, running
/// tickets, `parked` (the ids this host holds that are stopped; the text
/// line `holding a lane while parked: <ids>`, left out when there are
/// none), `parks` (every parked ticket with its reason, taker and since
/// when; the text line `parked: <n>` counts them), builds and
/// `conditions` (every open wait condition: name, role, since when, the
/// tickets waiting, whether it alerted, and what its alert names).
/// `GET /api/status` returns the same payload.
pub fn status(
    config: &Config,
    clock: &Arc<dyn Clock>,
    shared: &Shared,
) -> Result<(Value, String), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let mut held = Vec::new();
    for name in config.hosts.keys() {
        held.extend(store.held_by(&holder(name))?);
    }
    let parked = parked(&store, &held)?;
    let parks = store.parks()?;
    // Merge-held tickets keep their lanes (move.md, section 3): those that
    // hold a claim and take a lane now are the lanes merge holds take. A
    // parked ticket, or one waiting to be admitted, keeps its claim and takes
    // none.
    let merge_held = store.merge_holds()?;
    // Tickets whose merge waits for a second review or a role's approval
    // (move.md, "A second review for named paths").
    let second_review: Vec<_> = store
        .open_waits()?
        .into_iter()
        .filter(|open| open.cause.as_deref() == Some("second_review"))
        .collect();
    let mut merge_held_lanes = 0;
    for (ticket, _) in &merge_held {
        if held.contains(ticket) && dispatcher::takes_lane(&store, *ticket)? {
            merge_held_lanes += 1;
        }
    }
    let conditions = store.open_conditions()?;
    let dispatch_stops = store.dispatch_stops()?;
    let lanes = host_lanes(&store, config, shared, &config.service.host)?;
    let lane_cap = dispatcher::caps(&store, config, shared, &config.service.host)?.lanes;
    let state = shared.lock().clone();
    let slots = shared.slots(&config.service.host);
    // The lanes held with no model job running: on CI, between steps, or
    // waiting for a job slot (worker.md section 6a).
    // A job sent to the review worker runs under its slots, so a lane whose
    // review or verify job runs there is not waiting either.
    let review_running = shared.slots(crate::store::REVIEW_WORKER).job_tickets();
    let waiting = |taking: &[crate::types::TicketId], slots: &super::gate::BuildSlots| {
        let running = slots.job_tickets();
        taking
            .iter()
            .filter(|id| !running.contains(id) && !review_running.contains(id))
            .count()
    };
    let jobs_text = |slots: &super::gate::BuildSlots, cap: Option<u32>| match cap {
        Some(cap) => format!("{} of {cap}", slots.jobs_in_use()),
        None => slots.jobs_in_use().to_string(),
    };
    let job_cap = dispatcher::job_caps(&store, config, shared, &config.service.host, lane_cap)?.cap;
    let mut hosts = Vec::new();
    let mut host_lines = Vec::new();
    for name in config.host_order() {
        let caps = dispatcher::caps(&store, config, shared, name)?;
        let host_slots = shared.slots(name);
        let taking = host_lanes(&store, config, shared, name)?.taking;
        let in_use = taking.len();
        let waiting_here = waiting(&taking, &host_slots);
        let job_cap_here = dispatcher::job_caps(&store, config, shared, name, caps.lanes)?.cap;
        let in_process = !config.remote(name);
        let connected = dispatcher::connected(config, shared, name);
        let down_since = super::hosts::down_since(&store, config, shared, name)?;
        let now = crate::ports::job_runner::remote::now_ms();
        let alert = super::hosts::alerting(config, down_since, now);
        // The guarded disks' free space and, for a host whose builds run
        // here, each slot directory's size (repos.md section 3).
        let gauges = host_slots.gauges();
        let disks: Vec<String> = gauges
            .iter()
            .flat_map(|read| &read.disks)
            .map(|disk| format!("{} {} GB free", disk.path, disk.free_gb))
            .collect();
        let slot_dirs = match connected {
            true => super::slot::slot_dirs(config, shared, name),
            false => Vec::new(),
        };
        let mut sizes: Vec<String> = slot_dirs
            .iter()
            .map(|size| format!("{} {} {} GB", size.repo, size.dir, size.gb))
            .collect();
        if !disks.is_empty() {
            sizes.insert(0, format!("disks: {}", disks.join(", ")));
        }
        let test_threads = test_threads_of(config, shared, name);
        let worker = worker_of(shared, name, in_process);
        // A worker host's token, when it needs saying; yardd's own host
        // has no worker.
        let token = match in_process {
            true => None,
            false => super::workers::token_state(&store, name)?,
        };
        hosts.push(json!({
            "name": name,
            "connected": connected,
            "in_process": in_process,
            "slot_dirs": slot_dirs.iter().map(|size| json!({
                "repo": size.repo, "dir": size.dir, "slot_dir_gb": size.gb,
            })).collect::<Vec<_>>(),
            "down_since": down_since,
            "alert": alert,
            "lanes": {"in_use": in_use, "cap": caps.lanes, "waiting": waiting_here},
            "job_slots": {"in_use": host_slots.jobs_in_use(), "cap": job_cap_here},
            "builds": {"in_use": host_slots.in_use(), "cap": caps.builds},
            "test_threads": test_threads,
            "guards": host_slots.gauges_json(),
            "worker_token": super::workers::TokenState::json(token),
            "worker": worker_json(&worker),
        }));
        let standing = match (connected, down_since) {
            (true, _) => "connected".to_string(),
            (false, Some(at)) if alert => format!(
                "DOWN since {at} (ms since the epoch), over host_alert_secs; if it will not \
                 return, yard host forget {name}"
            ),
            (false, Some(at)) => format!("down since {at} (ms since the epoch)"),
            (false, None) => "never connected".to_string(),
        };
        let past: Vec<String> = crate::gauges::Limit::ALL
            .into_iter()
            .filter_map(|limit| {
                host_slots
                    .passed(limit)
                    .map(|why| format!("; past its {} floor: {why}", limit.name()))
            })
            .collect();
        host_lines.push(format!(
            "\nhost {name}: {standing}; lanes {in_use} of {}; waiting {waiting_here}; jobs {}; builds {} of {}; test_threads {}{}",
            caps.lanes,
            jobs_text(&host_slots, job_cap_here),
            host_slots.in_use(),
            caps.builds,
            test_threads.map_or("unknown".to_string(), |n| n.to_string()),
            past.concat()
        ));
        host_lines.push(worker_line(&worker));
        if let Some(token) = token {
            host_lines.push(format!("; {}", token.line(name)));
        }
        if !sizes.is_empty() {
            host_lines.push(format!("\n  {}", sizes.join("; ")));
        }
    }
    // The review worker registers as its own host, with job slots and no
    // lanes (worker.md section 6a); it is shown while connected, and when
    // yardd refused it, as not connected with why (t-719).
    let review = crate::store::REVIEW_WORKER;
    let review_connected = shared.workers.get(review).is_some();
    let review_refused =
        worker_of(shared, review, false).is_some_and(|sent| sent.refused.is_some());
    if review_connected || review_refused {
        let review_slots = shared.slots(review);
        let cap = dispatcher::job_caps(&store, config, shared, review, 0)?.cap;
        let worker = worker_of(shared, review, false);
        hosts.push(json!({
            "name": review,
            "connected": review_connected,
            "in_process": false,
            "job_slots": {"in_use": review_slots.jobs_in_use(), "cap": cap},
            "test_threads": test_threads_of(config, shared, review),
            "worker": worker_json(&worker),
        }));
        host_lines.push(format!(
            "\nhost {review}: {}; jobs {}; test_threads {}{}",
            if review_connected {
                "connected"
            } else {
                "not connected"
            },
            jobs_text(&review_slots, cap),
            test_threads_of(config, shared, review)
                .map_or("unknown".to_string(), |n| n.to_string()),
            worker_line(&worker)
        ));
    }
    let unplaced: Vec<_> = state
        .unplaced
        .iter()
        .map(|(ticket, (repo, why))| json!({"ticket": ticket, "repo": repo, "why": why}))
        .collect();
    let costless = store.jobs_without_cost()?;
    let at_zero = store.jobs_at_zero()?;
    // Each repo's release hold (order.md, Amendment 2026-12-09): the merges
    // held are the tickets waiting on `release:<repo>`.
    let releases: Vec<(String, Value, String)> = state
        .release
        .iter()
        .map(|(repo, release)| {
            let held = conditions
                .iter()
                .find(|open| open.name == crate::store::release_condition(repo))
                .map_or(0, |open| open.tickets.len());
            let (value, line) = match release {
                super::hold::Release::Unread => (
                    json!({"repo": repo, "state": "unread"}),
                    "release: not read yet, so merges are held".to_string(),
                ),
                super::hold::Release::Green => (
                    json!({"repo": repo, "state": "green"}),
                    "release: green".to_string(),
                ),
                super::hold::Release::Red(run) => (
                    json!({
                        "repo": repo,
                        "state": "red",
                        "since": run.since,
                        "run": run.run,
                        "url": run.url,
                        "failed": run.failed,
                        "held": held,
                    }),
                    format!(
                        "release: red since {}, run {}, {held} merges held",
                        crate::store::format_at(run.since),
                        run.run
                    ),
                ),
            };
            (repo.clone(), value, line)
        })
        .collect();
    // A red main whose repo sets `red_main_holds_merges = false` is red and
    // holds nothing (order.md, Amendment 2026-12-12).
    let (red_held, red_not_held): (Vec<String>, Vec<String>) =
        state.red.iter().cloned().partition(|repo| {
            config
                .repos
                .get(repo)
                .is_none_or(|settings| settings.red_main_holds_merges)
        });
    let value = json!({
        "host": config.service.host,
        "paused": state.paused,
        "pause_reason": state.pause_reason,
        "red": state.red,
        "red_merges_not_held": red_not_held,
        "release": releases.iter().map(|(_, value, _)| value).collect::<Vec<_>>(),
        "running": state.running,
        "parked": parked,
        "parks": parks.iter().map(|park| json!({
            "ticket": park.ticket,
            "reason": park.reason,
            "taker": park.taker,
            "since": park.since,
        })).collect::<Vec<_>>(),
        "merge_held": merge_held.iter().map(|(ticket, hold)| json!({
            "ticket": ticket,
            "by": hold.by,
            "why": hold.why,
            "since": hold.since,
        })).collect::<Vec<_>>(),
        "merge_held_lanes": merge_held_lanes,
        "second_review": second_review.iter().map(|open| json!({
            "ticket": open.ticket,
            "detail": open.detail,
            "since": open.since.0,
        })).collect::<Vec<_>>(),
        "conditions": conditions.iter().map(|open| json!({
            "name": open.name,
            "role": open.role,
            "since": open.since,
            "tickets": open.tickets,
            "alerted": open.alerted,
            "detail": open.detail,
        })).collect::<Vec<_>>(),
        "lanes": {"in_use": lanes.taking.len(), "cap": lane_cap, "waiting": waiting(&lanes.taking, &slots)},
        "job_slots": {"in_use": slots.jobs_in_use(), "cap": job_cap},
        "builds": {"in_use": slots.in_use(), "cap": slots.cap()},
        "hosts": hosts,
        "unplaced": unplaced,
        "keys": state.keys,
        "jobs_without_cost": costless,
        "jobs_at_zero": at_zero,
        "dispatch_stops": dispatch_stops,
    });
    let mut text = match (state.paused, &state.pause_reason) {
        (true, Some(reason)) => format!("launching: paused: {reason}"),
        (true, None) => "launching: paused".to_string(),
        (false, _) => "launching: on".to_string(),
    };
    let list = |items: Vec<String>| match items.is_empty() {
        true => "none".to_string(),
        false => items.join(", "),
    };
    text += &format!("\nred main, merges held: {}", list(red_held));
    let mut repo_lines: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for repo in &red_not_held {
        repo_lines
            .entry(repo.as_str())
            .or_default()
            .push("main: red, merges not held");
    }
    for (repo, _, line) in &releases {
        repo_lines.entry(repo.as_str()).or_default().push(line);
    }
    for (repo, lines) in repo_lines {
        text += &format!("\nrepo {repo}:");
        for line in lines {
            text += &format!("\n  {line}");
        }
    }
    let running = state.running.iter().map(ToString::to_string).collect();
    text += &format!("\nrunning: {}", list(running));
    text += &match parks.len() {
        0 => "\nparked: none".to_string(),
        count => format!("\nparked: {count}"),
    };
    if !parked.is_empty() {
        let held: Vec<String> = parked.iter().map(ToString::to_string).collect();
        text += &format!("\nholding a lane while parked: {}", held.join(", "));
    }
    let ids = merge_held.iter().map(|(ticket, _)| ticket.to_string());
    text += &format!("\nmerge held: {}", list(ids.collect()));
    if !merge_held.is_empty() {
        text += &format!(" ({merge_held_lanes} lanes held by merge holds)");
    }
    for open in &second_review {
        text += &format!(
            "\nmerge waits on a second review: {}: {}",
            open.ticket,
            open.detail.as_deref().unwrap_or("")
        );
    }
    text += &format!("\nlanes: {} of {lane_cap}", lanes.taking.len());
    text += &format!("\nwaiting: {}", waiting(&lanes.taking, &slots));
    text += &format!("\njobs: {}", jobs_text(&slots, job_cap));
    text += &format!("\nbuilds: {} of {}", slots.in_use(), slots.cap());
    text += &host_lines.concat();
    for (ticket, (repo, why)) in &state.unplaced {
        text += &format!("\nunplaced: {ticket} ({repo}): {why}");
    }
    for (step, runners) in &costless {
        for (runner, jobs) in runners {
            text += &format!(
                "\njobs_without_cost: {step}\t{runner}\t{} without cost ({} before cost_source)",
                jobs.count, jobs.before_source
            );
        }
    }
    for (step, count) in &at_zero {
        text += &format!("\njobs_at_zero: {step}\t{count}");
    }
    let now = store.now();
    for park in &parks {
        let minutes = (now.0 - park.since.0).max(0) / 60_000;
        text += &format!(
            "\npark: {}\t{}\t{}\t{}",
            park.ticket,
            park.reason,
            park.taker,
            age(minutes)
        );
    }
    for (ticket, hold) in &merge_held {
        let minutes = (now.0 - hold.since.0).max(0) / 60_000;
        text += &format!(
            "\nmerge hold: {ticket}\t{}\t{}\t{}",
            hold.by,
            age(minutes),
            hold.why
        );
    }
    for open in &conditions {
        let minutes = (now.0 - open.since.0).max(0) / 60_000;
        text += &format!(
            "\nwait: {}\t{}\t{} tickets\t{}",
            open.name,
            open.role,
            open.tickets.len(),
            age(minutes)
        );
        if let Some(detail) = &open.detail {
            text += &format!("\t{detail}");
        }
    }
    for stop in &dispatch_stops {
        text += &format!("\n{}", stop.line());
    }
    Ok((value, text))
}

/// An age in whole minutes, as `45m`, `3h 5m` or `2d 4h`.
fn age(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{m}m"),
        m if m < 24 * 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{}d {}h", m / (24 * 60), m / 60 % 24),
    }
}

/// Refuse a command that names `owner` as the actor it writes as, from
/// every peer, admin included, under every `enforce` value: an owner write
/// needs the passkey, so it comes only from the console. `post --from` and
/// `close --by` refuse `admin` too: `admin` is an actor, not a name to write
/// on the board under. Elsewhere admin may still name itself. Runs on the
/// request as sent, before yardd fills an absent `--by` with the actor.
fn refuse_reserved(command: &Command) -> Result<(), CliError> {
    let board = matches!(
        command,
        Command::Post(crate::cli::PostArgs { .. })
            | Command::Close(_)
            | Command::React(_)
            | Command::Work { .. }
            | Command::Topic { .. }
    );
    // A park's topic is closed by the store when the park ends, never by a
    // caller who names yardd: that would leave the ticket stopped and
    // unlisted.
    if matches!(command, Command::Close(CloseArgs { by, .. }) if by == "yardd") {
        return Err(CliError::Service(
            "yardd takes no close from yardd on the socket; yardd closes its own topics".into(),
        ));
    }
    // A ticket yardd filed is its own failure report and gets no note: like
    // `owner`, `yardd` is reserved, and no caller files one as yardd under
    // any `enforce` value. yardd files its own in the store, not here.
    if matches!(command, Command::Ticket { command: TicketCommand::New(new) } if new.by.as_deref() == Some("yardd"))
    {
        return Err(CliError::Service(
            "yardd takes no ticket filed by yardd on the socket; yardd is reserved and files its own".into(),
        ));
    }
    match claimed_name(command) {
        Some(name) if name == crate::store::OWNER || (board && name == "admin") => {
            Err(CliError::Service(format!(
                "yardd takes no {} from {name} on the socket; the owner writes from the console",
                command_word(command)
            )))
        }
        _ => Ok(()),
    }
}

/// The field of `command` that names a file, when one does. The socket
/// carries content only: the client reads a file and sends its text as
/// stdin, and yardd never opens a path a caller names, which could be any
/// file yardd can read. The match lists every command, so a new one that
/// carries a path is decided here.
fn names_a_path(command: &Command) -> Option<&'static str> {
    match command {
        // The client sends the file's text; with none, yardd would open it.
        Command::Pipeline {
            command: crate::cli::PipelineCommand::Check { text: None, .. },
        } => Some("file"),
        Command::Pipeline { .. } => None,
        Command::Role {
            command: crate::cli::RoleCommand::Picture { file, .. },
        } => file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "file"),
        Command::Role {
            command: crate::cli::RoleCommand::Add { charter, .. },
        } => (charter.as_os_str() != "-").then_some("charter"),
        Command::Ticket { command } => match command {
            TicketCommand::New(new) => new
                .body_file
                .as_ref()
                .filter(|path| path.as_os_str() != "-")
                .map(|_| "body_file"),
            TicketCommand::Edit(crate::cli::EditArgs { body_file, .. })
            | TicketCommand::Capture(TicketCaptureArgs { body_file, .. }) => body_file
                .as_ref()
                .filter(|path| path.as_os_str() != "-")
                .map(|_| "body_file"),
            TicketCommand::Show(_)
            | TicketCommand::Template(_)
            | TicketCommand::List(_)
            | TicketCommand::Label(_)
            | TicketCommand::Milestone(_)
            | TicketCommand::Hold(crate::cli::HoldArgs { .. })
            | TicketCommand::Ready
            | TicketCommand::Place(_)
            | TicketCommand::Close(_)
            | TicketCommand::Return(_)
            | TicketCommand::Tier(_)
            | TicketCommand::Priority(_)
            | TicketCommand::FixesMain(_)
            | TicketCommand::Mark(crate::cli::MarkArgs { .. })
            | TicketCommand::Block(_)
            | TicketCommand::Unblock(_) => None,
        },
        // A post's files go up in chunks first and travel as ids.
        Command::Post(crate::cli::PostArgs { files, .. }) if !files.is_empty() => Some("file"),
        // The client reads a card file and sends its text as `card_body`.
        Command::Post(crate::cli::PostArgs { card: Some(_), .. }) => Some("card"),
        // `card check` is local: the client opens the file, never yardd.
        Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Check { .. },
        }) => Some("file"),
        Command::File {
            command: crate::cli::FileCommand::Get { .. },
        } => Some("out"),
        Command::File { .. } => None,
        Command::Answer(crate::cli::AnswerArgs { text_file, .. })
        | Command::Post(crate::cli::PostArgs { text_file, .. }) => text_file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "text_file"),
        Command::Unpark(crate::cli::UnparkArgs {
            ruling_file, body, ..
        }) => [(ruling_file, "ruling_file"), (body, "body")]
            .into_iter()
            .find(|(path, _)| path.as_ref().is_some_and(|path| path.as_os_str() != "-"))
            .map(|(_, field)| field),
        Command::Import {
            command: ImportCommand::Github { parks, .. },
        } => parks
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "parks"),
        Command::Park {
            command: ParkCommand::Bundle { out, .. },
        } => (out.as_os_str() != "-").then_some("out"),
        Command::Job {
            command: JobCommand::End { form, .. },
        } => form
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "form"),
        Command::Job {
            command: JobCommand::Run { prompt_file, .. },
        } => prompt_file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "prompt_file"),
        // The caller writes `--out`; the client sends none.
        Command::Export(ExportArgs { out, .. }) => out.as_ref().map(|_| "out"),
        Command::Claim(_)
        | Command::Decision { .. }
        | Command::Milestone { .. }
        | Command::Settle(_)
        | Command::Run(_)
        | Command::Events(_)
        | Command::Ack(_)
        | Command::Approve(_)
        | Command::Adopt(_)
        | Command::Park { .. }
        | Command::Diagnose { .. }
        | Command::Note(_)
        | Command::Pause(_)
        | Command::Resume(_)
        | Command::Caps(_)
        | Command::Set(_)
        | Command::Settings
        | Command::Status(_)
        | Command::Read(crate::cli::ReadArgs { .. })
        | Command::Close(_)
        | Command::React(_)
        | Command::Wait(_)
        | Command::Work { .. }
        | Command::Topic { .. }
        | Command::Role {
            command: crate::cli::RoleCommand::Mark { .. } | crate::cli::RoleCommand::Remove { .. },
        }
        | Command::Token { .. }
        | Command::Owner { .. }
        | Command::Push { .. }
        | Command::Commitment { .. }
        | Command::Lesson { .. }
        | Command::Archive { .. }
        | Command::Miss(_)
        | Command::Session { .. }
        | Command::Journal { .. }
        | Command::Search(crate::cli::SearchArgs { .. })
        | Command::Query(_)
        | Command::Activation { .. }
        | Command::Improve { .. }
        | Command::Ledger { .. }
        | Command::Job { .. }
        | Command::Build(_)
        | Command::Tools { .. }
        | Command::Deploy { .. }
        | Command::Host { .. }
        | Command::Alert { .. }
        | Command::Review { .. }
        | Command::Config { .. }
        | Command::Restart { .. }
        | Command::Lane { .. }
        | Command::GhToken(_)
        | Command::Credential(_)
        | Command::Waits(_)
        | Command::Flake { .. }
        | Command::Check { .. } => None,
    }
}

/// The line a resume posts, or why it is refused: a role may not lift the
/// owner's pause, and lifting another name's pause needs a reason.
fn resume_line(
    name: &str,
    paused_by: &str,
    role: bool,
    why: Option<&str>,
) -> Result<String, CliError> {
    if role && paused_by == crate::store::OWNER {
        return Err(CliError::Service(
            "the owner paused launching: a role does not lift it; ask the owner".to_string(),
        ));
    }
    match why {
        Some(why) => Ok(format!("Resumed launching: {why}")),
        None if paused_by.is_empty() || paused_by == name => Ok("Resumed launching".to_string()),
        None => Err(CliError::Usage(format!(
            "{paused_by} paused launching: give --why, which is sent to them"
        ))),
    }
}

/// The command's name, as it is serialized: `ticket`, `claim`, `token`.
fn command_word(command: &Command) -> String {
    match serde_json::to_value(command) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(serde_json::Value::Object(map)) => map.keys().next().cloned().unwrap_or_default(),
        _ => String::new(),
    }
}

/// The command's words down to its subcommand: `ticket new`, `unpark`.
fn command_words(command: &Command) -> String {
    let mut words = Vec::new();
    let mut value = serde_json::to_value(command).unwrap_or_default();
    loop {
        match value {
            serde_json::Value::String(word) => {
                words.push(word);
                break;
            }
            serde_json::Value::Object(mut map) => {
                let Some(word) = map.keys().next().cloned() else {
                    break;
                };
                words.push(word.clone());
                // The fields of a subcommand sit under `command`.
                value = match map.remove(&word) {
                    Some(serde_json::Value::Object(mut fields)) => {
                        fields.remove("command").unwrap_or_default()
                    }
                    _ => serde_json::Value::Null,
                };
            }
            _ => break,
        }
    }
    words.join(" ")
}

/// `commitment add` and `lesson add`: their `--role` is the row's owner.
fn adds_for_a_role(command: &Command) -> bool {
    matches!(
        command,
        Command::Commitment {
            command: CommitmentCommand::Add { .. }
        } | Command::Lesson {
            command: LessonCommand::Add { .. }
        }
    )
}

/// The actor a command names by argument, when it names one: `--by` on
/// `ack`, `unpark`, `adopt`, `answer`, `settle`, `pause`, `close`,
/// `ticket close`, `ticket tier`, `ticket edit` and `ticket priority`, `--from` on `post`, `--role` on `status`,
/// `commitment add` and `lesson add`, and `--by` on `miss` and
/// `session record`. A `--holder` is not the caller's name: the table
/// decides who may give one.
fn claimed_name(command: &Command) -> Option<&str> {
    match command {
        Command::Ack(AckArgs { by, .. })
        | Command::Approve(ApproveArgs { by, .. })
        | Command::Unpark(crate::cli::UnparkArgs { by, .. })
        | Command::Adopt(AdoptArgs { by, .. })
        | Command::Import {
            command: ImportCommand::Github { by, .. },
        }
        | Command::Export(ExportArgs {
            command: Some(crate::cli::ExportCommand::Github { by, .. }),
            ..
        })
        | Command::Answer(crate::cli::AnswerArgs { by, .. })
        | Command::Settle(crate::cli::SettleArgs { by, .. })
        | Command::Decision {
            command:
                DecisionCommand::Record { by, .. }
                | DecisionCommand::Use { by, .. }
                | DecisionCommand::End { by, .. },
        }
        | Command::Milestone {
            command: crate::cli::MilestoneCommand::Rank { by, .. },
        }
        | Command::Pause(PauseArgs { by, .. })
        | Command::Job {
            command: JobCommand::Stop { by, .. } | JobCommand::Retool { by, .. },
        }
        | Command::Tools {
            command: ToolsCommand::Deploy { by, .. },
        }
        | Command::Host {
            command: HostCommand::Forget { by, .. } | HostCommand::Resume { by, .. },
        }
        | Command::Alert {
            command: crate::cli::AlertCommand::Hand { by, .. },
        }
        | Command::Lane {
            command: LaneCommand::Stop { by, .. },
        }
        | Command::Ticket {
            command:
                TicketCommand::Close(TicketCloseArgs { by, .. })
                | TicketCommand::Return(TicketReturnArgs { by, .. })
                | TicketCommand::Tier(TicketTierArgs { by, .. })
                | TicketCommand::Edit(crate::cli::EditArgs { by, .. })
                | TicketCommand::Capture(TicketCaptureArgs { by, .. })
                | TicketCommand::Place(TicketPlaceArgs { by, .. })
                | TicketCommand::Priority(TicketPriorityArgs { by, .. })
                | TicketCommand::FixesMain(TicketFixesMainArgs { by, .. })
                | TicketCommand::Hold(crate::cli::HoldArgs { by, .. })
                | TicketCommand::Mark(crate::cli::MarkArgs { by, .. }),
        }
        | Command::Park {
            command: ParkCommand::Move { by, .. },
        }
        | Command::Diagnose {
            command: DiagnoseCommand::Again { by, .. },
        }
        | Command::Note(NoteArgs { by, .. })
        | Command::Work {
            command:
                WorkCommand::Open { by, .. }
                | WorkCommand::Hide { by, .. }
                | WorkCommand::Show { by, .. },
        }
        | Command::Topic {
            command:
                TopicCommand::Place { by, .. }
                | TopicCommand::Rename { by, .. }
                | TopicCommand::Attach { by, .. }
                | TopicCommand::Reopen { by, .. }
                | TopicCommand::Detach { by, .. },
        }
        | Command::Activation {
            command: ActivationCommand::Start { by, .. },
        }
        | Command::Role {
            command:
                crate::cli::RoleCommand::Mark { by, .. } | crate::cli::RoleCommand::Picture { by, .. },
        }
        | Command::Ledger {
            command:
                crate::cli::LedgerCommand::Measure { by, .. }
                | crate::cli::LedgerCommand::Outcome { by, .. },
        }
        | Command::File {
            command:
                crate::cli::FileCommand::Get { by, .. }
                | crate::cli::FileCommand::Rm { by, .. }
                | crate::cli::FileCommand::Begin { by, .. }
                | crate::cli::FileCommand::Chunk { by, .. }
                | crate::cli::FileCommand::End { by, .. }
                | crate::cli::FileCommand::Read { by, .. },
        } => by.as_deref(),
        Command::Ticket {
            command: TicketCommand::New(new),
        } => new.by.as_deref(),
        Command::Close(CloseArgs { by: name, .. })
        | Command::Post(crate::cli::PostArgs { from: name, .. })
        | Command::React(crate::cli::ReactArgs { from: name, .. }) => Some(name),
        Command::Status(StatusArgs { role, .. }) => role.as_deref(),
        Command::Commitment {
            command: CommitmentCommand::Add { role, .. },
        }
        | Command::Lesson {
            command: LessonCommand::Add { role, .. },
        } => Some(role),
        Command::Miss(MissArgs { by, .. })
        | Command::Session {
            command: SessionCommand::Record { by, .. } | SessionCommand::Reset { by, .. },
        } => by.as_deref(),
        _ => None,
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

/// `yard park bundle` for `caller`: the park's commit, as a bundle the
/// runner on the ticket's host writes, and `park.bundled` recorded. The
/// answer carries the bundle in base64, which the client writes to its
/// `--out`.
pub fn park_bundle(
    store: &Store,
    lanes: &dyn super::Lanes,
    ticket: TicketId,
    caller: &actor::Actor,
) -> Result<Output, CliError> {
    let by = caller.name();
    let admin = matches!(caller, actor::Actor::Admin);
    let park = store.park_commit(ticket, &by, admin)?;
    let refused = |why: String| CliError::Service(format!("{ticket}'s commit not bundled: {why}"));
    let bundled = lanes
        .park_bundle(ticket, park.outgoing.clone())?
        .ok_or_else(|| refused("it has no worktree on its host".to_string()))?;
    if let Some(held) = park.held.as_ref().filter(|held| **held != bundled.commit) {
        return Err(refused(format!(
            "the worktree's head is {}, not {}, the head the park holds",
            bundled.commit.0, held.0
        )));
    }
    let Some(bundle) = bundled.bundle else {
        return Err(refused(format!(
            "the runner gave no bundle of {}",
            bundled.commit.0
        )));
    };
    store.record_park_bundle(ticket, &park, &bundled.commit, &by, admin)?;
    let value = serde_json::json!({
        "ticket": ticket,
        "commit": bundled.commit,
        "ref": park.reference,
        "bundle_ref": crate::ports::git::live::bundle::bundle_ref(ticket),
        "bundle": bundle,
    });
    let text = format!("{} {}", bundled.commit.0, park.reference);
    Ok(Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// Send one request to the `yardd` serving `socket` and return its answer.
pub fn ask(socket: &Path, request: &Request) -> Result<Output, CliError> {
    ask_within(socket, request, None)
}

/// [`ask`], giving up on an answer that takes longer than `within`, in all:
/// connecting, sending and every read of the answer, so a peer that trickles
/// bytes does not keep it past `within`. A refused connection, a broken one,
/// or one closed with no answer is [`CliError::Unreachable`]: `yardd` gave no
/// answer, as when it restarts. One that takes longer than `within` once
/// connected is [`CliError::TimedOut`]. An answer that is not text, or not
/// JSON, is neither.
pub fn ask_within(
    socket: &Path,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    let Some(within) = within else {
        return ask_socket(socket, request);
    };
    // The ask runs on a thread of its own so that the time it takes is the
    // caller's to cut off; one that outlives it ends with the process.
    let (tx, rx) = std::sync::mpsc::channel();
    let (path, request) = (socket.to_path_buf(), request.clone());
    std::thread::spawn(move || {
        let _ = tx.send(ask_socket(&path, &request));
    });
    rx.recv_timeout(within).unwrap_or_else(|_| {
        // A connect to a socket file is refused or made at once, so a cut
        // here is on a `yardd` that was reached.
        Err(CliError::TimedOut(format!(
            "yardd on {} gave no answer in {:?}. Start yardd, or pass --direct \
             to open the database directly (tests and recovery only)",
            socket.display(),
            within
        )))
    })
}

fn ask_socket(socket: &Path, request: &Request) -> Result<Output, CliError> {
    let unreachable = |error: std::io::Error| {
        CliError::Unreachable(format!(
            "yardd is not answering on {}: {error}. Start yardd, or pass --direct \
             to open the database directly (tests and recovery only)",
            socket.display()
        ))
    };
    let mut stream = UnixStream::connect(socket).map_err(unreachable)?;
    let mut body = serde_json::to_vec(request)?;
    body.push(b'\n');
    stream.write_all(&body).map_err(unreachable)?;
    let mut line = String::new();
    match BufReader::new(&stream).read_line(&mut line) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            return Err(CliError::Service(format!(
                "yardd on {} answered with text that is not UTF-8",
                socket.display()
            )));
        }
        Err(error) => return Err(unreachable(error)),
    }
    if line.trim().is_empty() {
        return Err(CliError::Unreachable(format!(
            "yardd on {} closed the connection with no answer",
            socket.display()
        )));
    }
    match serde_json::from_str(&line)? {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(CliError::Service(error)),
    }
}

/// Send one request to `yardd`'s network API at `url`, its token as the
/// bearer, and return its answer. A URL [`crate::config::check_url`]
/// refuses, or a request with no token, is refused before anything is sent.
pub fn ask_url(url: &str, request: &Request) -> Result<Output, CliError> {
    ask_url_within(url, request, None)
}

/// [`ask_url`], giving up on an answer that takes longer than `within`:
/// [`CliError::Unreachable`] when it was still connecting, else
/// [`CliError::TimedOut`].
pub fn ask_url_within(
    url: &str,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    crate::config::check_url(url).map_err(CliError::Usage)?;
    let Some(token) = &request.token else {
        return Err(CliError::Usage(format!(
            "{url}: the network API needs a token: set YARD_TOKEN or [client] token_file"
        )));
    };
    let body = Request {
        token: None,
        ..request.clone()
    };
    let endpoint = format!("{}{}", url.trim_end_matches('/'), super::console::COMMAND);
    // A refused, broken or timed-out connection is [`CliError::Unreachable`],
    // an answer that does not come in time is [`CliError::TimedOut`];
    // any other failure, such as a TLS one, or an answer that is not UTF-8,
    // is not cured by asking again.
    let unreachable = |error: ureq::Error| {
        let message = format!("yardd is not answering at {url}: {error}");
        match error {
            ureq::Error::Io(ref io) if io.kind() == std::io::ErrorKind::InvalidData => {
                CliError::Service(message)
            }
            ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => {
                CliError::Unreachable(message)
            }
            ureq::Error::Timeout(_) => CliError::TimedOut(message),
            ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::Protocol(_) => {
                CliError::Unreachable(message)
            }
            _ => CliError::Service(message),
        }
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // A redirect could carry the token to another address.
        .max_redirects(0)
        // `check_url` let a plain http URL through because it is loopback,
        // which no proxy of the environment may carry on: the request would
        // cross the network in the clear. An https one is encrypted to its
        // host, whatever proxy tunnels it.
        .proxy(match url.starts_with("http://") {
            true => None,
            false => ureq::Proxy::try_from_env(),
        })
        .user_agent("yard")
        .timeout_global(within)
        // Still connecting at the limit is not reaching `yardd`. Where both
        // limits are met, ureq names the one of the phase it is in.
        .timeout_connect(within)
        .build()
        .into();
    let mut answer = agent
        .post(&endpoint)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(&body)?)
        .map_err(unreachable)?;
    let status = answer.status();
    let text = answer
        .body_mut()
        .with_config()
        .limit(MAX_REQUEST * 64)
        .read_to_string()
        .map_err(unreachable)?;
    match serde_json::from_str(&text) {
        Ok(Response::Ok(output)) => Ok(output),
        Ok(Response::Error(error)) => Err(CliError::Service(error)),
        // An empty answer is not `yardd`'s: it did not answer, as when it
        // restarts behind a proxy.
        Err(_) if text.trim().is_empty() => Err(CliError::Unreachable(format!(
            "{url} answered {status} with no yard answer"
        ))),
        Err(_) => Err(CliError::Service(format!(
            "{url} answered {status} with no yard answer"
        ))),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn gh_token_answers_a_scoped_token_and_logs_its_calls_with_the_actor() {
        use crate::ports::github::live::stub::{Stub, reply};
        use crate::ports::github::live::tests::key_file;
        let stub = Stub::start(vec![
            reply(
                "GET /repos/example/widgets/installation",
                200,
                r#"{"id": 42, "app_slug": "agents"}"#,
            ),
            reply(
                "POST /app/installations/42/access_tokens",
                201,
                r#"{"token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z"}"#,
            ),
        ]);
        let dir = crate::testing::temp_path("gh-token");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = key_file("server-gh-token");
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        let lane = actor::Actor::Identity("lane:t-1".to_string());

        let tokens = TokenCache::default();
        let output = gh_token(&config, &lane, "example/widgets", false, false, &tokens).unwrap();

        assert_eq!(output.text, "ghs_1");
        // The conductor's adapter shares the cache, so its redactor sees the
        // issued token and no job can put it in a PR body.
        let conductor = crate::cli::live_github(&config, "main", &tokens).unwrap();
        assert_eq!(
            crate::ports::github::GitHub::held_tokens(&conductor),
            ["ghs_1"]
        );
        assert_eq!(
            output.value,
            json!({ "token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z" })
        );
        let sent: serde_json::Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
        assert_eq!(sent["permissions"], json!({ "contents": "read" }));
        assert_eq!(sent["repositories"], json!(["widgets"]));
        let store =
            Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let calls = store.github_calls(crate::types::Timestamp(0)).unwrap();
        assert_eq!(calls.len(), 3);
        assert!(
            calls
                .iter()
                .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1"))
        );
        assert_eq!(calls[2].1.outcome.as_deref(), Some("granted"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lane-host worker's token is the conductor's set; asked `--read-only`
    /// it is a lane's, `contents` read, so a fetch the worker has a runner
    /// make never puts a write token where jobs run (D-213-5, worker.md
    /// section 3).
    #[test]
    fn a_workers_read_only_gh_token_is_contents_read_and_nothing_wider() {
        use crate::ports::github::live::stub::{Stub, reply};
        use crate::ports::github::live::tests::key_file;
        let stub = Stub::start(vec![
            reply(
                "GET /repos/example/widgets/installation",
                200,
                r#"{"id": 42, "app_slug": "agents"}"#,
            ),
            reply(
                "POST /app/installations/42/access_tokens",
                201,
                r#"{"token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z"}"#,
            ),
            reply(
                "POST /app/installations/42/access_tokens",
                201,
                r#"{"token": "ghs_2", "expires_at": "2026-12-01T13:00:00Z"}"#,
            ),
        ]);
        let dir = crate::testing::temp_path("gh-token-ro");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = key_file("server-gh-token-ro");
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        let worker = actor::Actor::Identity("worker:mac".to_string());
        let tokens = TokenCache::default();
        gh_token(&config, &worker, "example/widgets", false, true, &tokens).unwrap();
        let sent: serde_json::Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
        assert_eq!(sent["permissions"], json!({ "contents": "read" }));
        // Asked for nothing narrower, the worker's set is the conductor's.
        gh_token(&config, &worker, "example/widgets", false, false, &tokens).unwrap();
        let sent: serde_json::Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
        assert_eq!(sent["permissions"]["contents"], "write");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A git smart-HTTP stand-in for GitHub that holds `token` to the
    /// `contents` permission the App API granted it: a read lists refs, and
    /// a push is refused with 403 unless it was granted `write`. Serves until
    /// `stop` is set. Returns its address.
    ///
    /// `permissions` is read at each request, since a job may ask the App for
    /// its token after the stand-in is up.
    pub(crate) fn git_server(
        token: &'static str,
        permissions: impl Fn() -> Value + Send + 'static,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> String {
        use base64::Engine;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let pkt = |text: &str| format!("{:04x}{text}", text.len() + 4);
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap_or_default();
                let mut authorization = None;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap_or_default();
                    match header.trim().split_once(':') {
                        None => break,
                        Some((name, value)) if name.eq_ignore_ascii_case("authorization") => {
                            authorization = value.trim().strip_prefix("Basic ").map(str::to_string);
                        }
                        Some(_) => {}
                    }
                }
                let given = authorization.as_ref().map(|encoded| {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded);
                    String::from_utf8_lossy(&bytes.unwrap_or_default()).to_string()
                });
                let write = permissions()["contents"] == "write";
                let (status, content_type, body) = match given {
                    None => ("401 Unauthorized", "text/plain", String::new()),
                    Some(given) if given != format!("x-access-token:{token}") => {
                        ("403 Forbidden", "application/json", "{}".to_string())
                    }
                    Some(_) if request.contains("/info/refs?service=git-upload-pack") => {
                        let refs = pkt(
                            "0000000000000000000000000000000000000000 capabilities^{}\0side-band-64k\n",
                        );
                        let body = format!("{}0000{refs}0000", pkt("# service=git-upload-pack\n"));
                        (
                            "200 OK",
                            "application/x-git-upload-pack-advertisement",
                            body,
                        )
                    }
                    Some(_)
                        if request.contains("/info/refs?service=git-receive-pack") && !write =>
                    {
                        let message = r#"{"message":"Write access to repository not granted."}"#;
                        ("403 Forbidden", "application/json", message.to_string())
                    }
                    // A granted write would go on to a POST this stand-in
                    // does not serve: the push then fails with 404, not 403.
                    Some(_) => ("404 Not Found", "text/plain", String::new()),
                };
                let challenge = match status.starts_with("401") {
                    true => "WWW-Authenticate: Basic realm=\"stub\"\r\n",
                    false => "",
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\n{challenge}Content-Type: {content_type}\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = (&stream).write_all(reply.as_bytes());
            }
        });
        addr
    }

    /// What a lane does with the token `yard gh-token` gives it (worker.md
    /// W6): it reads its repo and git's push with it is refused. The token is
    /// minted through `gh_token` against a stand-in GitHub API, which records
    /// the permissions asked; the stand-in git server grants what the API
    /// did. No network beyond loopback and no credential.
    #[test]
    fn a_lane_token_lists_its_repo_and_a_push_with_it_is_refused() {
        use crate::ports::github::live::stub::{Stub, reply};
        use crate::ports::github::live::tests::key_file;
        const TOKEN: &str = "ghs_laneTokenForTheRefusalTest0123456789";
        let api = Stub::serve(|line| match line {
            "GET /repos/example/widgets/installation" => {
                reply("", 200, r#"{"id": 42, "app_slug": "agents"}"#)
            }
            "POST /app/installations/42/access_tokens" => {
                let body = json!({"token": TOKEN, "expires_at": "2099-01-01T00:00:00Z"});
                reply("", 201, &body.to_string())
            }
            _ => reply("", 404, "{}"),
        });
        let dir = crate::testing::temp_path("lane-push");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = key_file("lane-push");
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", api.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        let lane = actor::Actor::Identity("lane:t-1".to_string());
        let minted = gh_token(
            &config,
            &lane,
            "example/widgets",
            false,
            false,
            &TokenCache::default(),
        )
        .unwrap();
        assert_eq!(minted.text, TOKEN);
        let asked = api
            .sent()
            .into_iter()
            .find(|sent| {
                sent.line
                    .starts_with("POST /app/installations/42/access_tokens")
            })
            .unwrap();
        let asked: Value = serde_json::from_str(&asked.body).unwrap();
        assert_eq!(asked["permissions"], json!({ "contents": "read" }));

        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let granted = asked["permissions"].clone();
        let addr = git_server(TOKEN, move || granted.clone(), stop.clone());
        let url = format!("http://x-access-token:{TOKEN}@{addr}/example/widgets.git");
        let git = |args: &[&str]| {
            crate::testing::command("git")
                .args(args)
                .current_dir(&dir)
                // The test server speaks plain http; a lane's own environment
                // allows only file and https.
                .env("GIT_ALLOW_PROTOCOL", "file:http")
                .env("GIT_AUTHOR_NAME", "lane")
                .env("GIT_AUTHOR_EMAIL", "lane@example.test")
                .env("GIT_COMMITTER_NAME", "lane")
                .env("GIT_COMMITTER_EMAIL", "lane@example.test")
                .output()
                .unwrap()
        };
        assert!(git(&["init", "--quiet"]).status.success());
        assert!(
            git(&["commit", "--quiet", "--allow-empty", "-m", "work"])
                .status
                .success()
        );
        let listed = git(&["ls-remote", &url]);
        let pushed = git(&["push", &url, "HEAD:refs/heads/yard-lane-test"]);
        stop.store(true, Ordering::SeqCst);

        assert!(
            listed.status.success(),
            "the lane token cannot read: {}",
            String::from_utf8_lossy(&listed.stderr)
        );
        let stderr = String::from_utf8_lossy(&pushed.stderr).replace(TOKEN, "<token>");
        assert!(!pushed.status.success(), "the push went through: {stderr}");
        assert!(
            stderr.contains("403"),
            "refused for another reason: {stderr}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_gh_token_issued_is_redacted_from_a_pr_body_the_conductor_sends() {
        use crate::ports::github::GitHub;
        use crate::ports::github::live::stub::{Stub, reply};
        use crate::ports::github::live::tests::key_file;
        use crate::ports::github::redact::{Redacting, Redactor};
        const SCOPED: &str = "ghs_scopedTokenForTheLane0123456789";
        // The first token is the scoped one; the conductor's own is another.
        let minted = AtomicUsize::new(0);
        let stub = Stub::serve(move |line| match line {
            "GET /repos/example/widgets/installation" => {
                reply("", 200, r#"{"id": 42, "app_slug": "agents"}"#)
            }
            "POST /app/installations/42/access_tokens" => {
                let token = match minted.fetch_add(1, Ordering::SeqCst) {
                    0 => SCOPED,
                    _ => "ghs_theConductorsOwnToken0123456789",
                };
                let body = json!({"token": token, "expires_at": "2099-01-01T00:00:00Z"});
                reply("", 201, &body.to_string())
            }
            _ => reply("", 200, "{}"),
        });
        let dir = crate::testing::temp_path("gh-redact");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = key_file("server-gh-redact");
        let text = crate::config::testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        let lane = actor::Actor::Identity("lane:t-1".to_string());
        // yardd's one cache: `gh-token` and every conductor pass share it.
        let tokens = Shared::new(1).tokens.clone();

        let output = gh_token(&config, &lane, "example/widgets", false, false, &tokens).unwrap();
        assert_eq!(output.text, SCOPED);

        // A pass's adapter, wrapped in the redactor `run_pass` builds.
        let conductor = crate::cli::live_github(&config, "main", &tokens).unwrap();
        let redactor = Redactor::from_config(&config, Box::new(|_| false));
        let github = Redacting {
            github: &conductor,
            redactor: &redactor,
        };
        github
            .set_pr_body(
                "example/widgets",
                crate::types::PrNumber(7),
                &format!("the job used {SCOPED} to push"),
            )
            .unwrap();

        let sent = stub.sent();
        let patch = sent
            .iter()
            .find(|sent| sent.line == "PATCH /repos/example/widgets/pulls/7")
            .unwrap();
        let body: Value = serde_json::from_str(&patch.body).unwrap();
        assert_eq!(body["body"], "the job used [redacted] to push");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_or_unconfigured_gh_token_request_still_leaves_a_row() {
        let dir = crate::testing::temp_path("gh-refused");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = crate::config::testing::text("yard.db");
        let config = Config::parse(&text, &dir).unwrap();
        let surveyor = actor::Actor::Identity("surveyor".to_string());
        let lane = actor::Actor::Identity("lane:t-1".to_string());

        assert!(
            gh_token(
                &config,
                &surveyor,
                "example/widgets",
                false,
                false,
                &TokenCache::default()
            )
            .is_err()
        );
        assert!(
            gh_token(
                &config,
                &lane,
                "example/unknown",
                false,
                false,
                &TokenCache::default()
            )
            .is_err()
        );

        let store =
            Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let rows: Vec<_> = store
            .github_calls(crate::types::Timestamp(0))
            .unwrap()
            .into_iter()
            .map(|(_, call)| (call.actor, call.route, call.outcome))
            .collect();
        let row = |actor: &str, repo: &str, outcome: &str| {
            (
                Some(actor.to_string()),
                repo.to_string(),
                Some(outcome.to_string()),
            )
        };
        assert_eq!(
            rows,
            [
                row("surveyor", "example/widgets", "refused"),
                row("lane:t-1", "example/unknown", "unconfigured"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lane or a caller with no token is refused an import under `off` and
    /// `warn`; a role and admin are admitted.
    #[test]
    fn the_import_refuses_a_lane_and_a_stranger_under_off_and_warn() {
        use crate::conductor::ConductorError;
        use crate::ports::github::BaseCi;
        struct NoLanes;
        impl Lanes for NoLanes {
            fn pass(
                &self,
                _: crate::types::TicketId,
                _: &Shared,
            ) -> Result<crate::conductor::Report, ConductorError> {
                unreachable!("no pass")
            }
            fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
                Ok(BaseCi::Green)
            }
            fn adopt(
                &self,
                _: crate::types::TicketId,
                _: &str,
                _: &str,
                _: bool,
            ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
                unreachable!("no adoption")
            }
        }
        let command = crate::cli::Cli::try_parse_from([
            "yard",
            "--config",
            "c",
            "import",
            "github",
            "example/widgets",
            "--dry-run",
        ])
        .unwrap()
        .command;
        for enforce in ["off", "warn"] {
            let text = crate::config::testing::text("yard.db").replacen(
                "enforce = \"off\"",
                &format!("enforce = \"{enforce}\""),
                1,
            );
            let config = Config::parse(&text, std::path::Path::new("")).unwrap();
            let server = Server {
                config: config.into(),
                clock: Arc::new(crate::ports::clock::fake::FakeClock::new(
                    crate::types::Timestamp(0),
                )),
                lanes: Arc::new(NoLanes),
                shared: Arc::new(Shared::new(1)),
                request_timeout: Duration::from_secs(1),
                response_timeout: Duration::from_secs(1),
            };
            let caller = |actor| actor::Caller {
                actor,
                token: actor::Presented::None,
            };
            let identity = |name: &str| caller(actor::Actor::Identity(name.to_string()));
            assert!(server.admit(&command, &identity("lane:t-1")).is_err());
            assert!(
                server
                    .admit(&command, &caller(actor::Actor::Uid(501)))
                    .is_err()
            );
            assert!(server.admit(&command, &identity("role:surveyor")).is_ok());
            assert!(server.admit(&command, &caller(actor::Actor::Admin)).is_ok());
        }
    }

    #[test]
    fn a_post_names_its_sender_so_warn_logs_a_mismatch() {
        let cli = crate::cli::Cli::try_parse_from([
            "yard", "--config", "c", "post", "--from", "surveyor", "--to", "all", "--kind", "note",
            "--text", "x",
        ])
        .unwrap();
        assert_eq!(claimed_name(&cli.command), Some("surveyor"));
    }
}
