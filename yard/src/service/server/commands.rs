//! The `Server` commands that run on the store, the lanes or the config.

use crate::StoreConfig;
use crate::ports::github::redact::RedactorConfig;

use std::time::Duration;

use serde_json::json;

use super::super::actor::{self, Caller, Presented};
use super::super::authz;
use super::super::holder;
use crate::cli::{
    CliError, Command, HostCommand, JobCommand, MilestoneCommand, Output, Pace, RestartCommand,
    SlotCommand, TicketCommand, execute_store_on, named, outcome, record_lane_stop, stop_why,
    wait_for_posts, woken_output,
};
use crate::config::Enforce;
use crate::dispatcher::{self, admit, pass};
use crate::ports::github::redact::{Redacting, Redactor};
use crate::store::{Store, StoreError, TicketState};
use crate::types::TicketId;

use super::checks::resume_line;
use super::*;

fn pinned_ticket(
    store: &Store,
    ticket: TicketId,
    config: &crate::config::Config,
) -> Result<Option<String>, StoreError> {
    if let Some(host) = store.placed_on(ticket)? {
        return Ok(Some(host));
    }
    Ok(store
        .last_event_named(ticket, "claim.done")?
        .map(|_| config.service.host.clone()))
}

impl Server {
    /// `yard export` and `ticket return`: written through the box's clone
    /// and the agents App (move.md sections 6 and 8).
    pub(super) fn move_command(&self, request: &Request) -> Result<Output, CliError> {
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
            code_host: &*github,
            redactor: &redactor,
            failed: &|| store.remover_failed(),
        };
        crate::cli::move_out(&request.command, &store, &self.config.get(), &*git, &github)
    }

    /// `ticket ready` and `milestone list`: a repo's lane share, as `yard
    /// set` has it in force, counted over the sets this service holds, read
    /// under one lock with the claims (order.md section 3).
    fn share_read(&self, command: &Command, store: &Store) -> Result<Output, CliError> {
        let config = crate::settings::in_force(&self.config.get(), store)?;
        let shares = {
            let state = self.shared.lock();
            dispatcher::Shares::count(store, &config, &state.running, &state.harness_resumed)?
        };
        crate::cli::share_read(command, store, &config, shares, Some(&self.shared))
    }

    /// `yard ticket place`, then the end of any check the placement
    /// superseded. No start of the ticket runs between the two, so a check
    /// waiting for a build slot cannot take it.
    pub(super) fn place(
        &self,
        command: &Command,
        ticket: TicketId,
        request: &Request,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let _fence = self.shared.starts.stop(ticket);
        let placed = self.execute_on_store(command, request, caller)?;
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let now = self.clock.now();
        let checks = crate::cli::end_superseded_checks(
            &store,
            ticket,
            &|key| self.shared.withdraw_build(key),
            &|key| {
                crate::service::hosts::stop_or_lease(
                    self.lanes.stop_job(ticket, key),
                    &self.config.get(),
                    &self.shared,
                    now.0,
                )?;
                Ok(())
            },
            // The dispatcher tries it again, and `yard status` lists it.
            &|key, error| {
                eprintln!("yardd: stopping {ticket}'s check {key}: {error}");
                match store.job_host(key) {
                    Ok(Some(host)) => {
                        self.shared
                            .stop_failed(key.to_string(), ticket, &host, error, now)
                    }
                    Ok(None) => {}
                    Err(error) => eprintln!("yardd: reading {key}'s host: {error}"),
                }
            },
        )?;
        crate::service::pass::free_ended(&store, &self.shared, &checks)?;
        Ok(placed)
    }

    /// A command the store runs, with the caller's grants and the table's
    /// guard: every command [`Self::execute`] does not run itself.
    pub(super) fn execute_on_store(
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
            .with_branch_heads(super::super::branch_heads(self.lanes.clone()))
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
                let events = store.newest_named(
                    *ticket,
                    &["parked", "unparked", "close.requested", "denial.corrected"],
                    i64::MAX,
                )?;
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
            // GitHub is read before an external hold is written, with
            // the token of the ticket's repo (move.md, section 3).
            Command::Ticket {
                command: TicketCommand::Hold(args),
            } if args.reads_github() => {
                let repo = store.ticket(args.ticket)?.repo;
                let (_, github) = self.lanes.move_ports(&repo)?;
                crate::cli::hold_external(&store, &self.config.get(), &*github, args)
            }
            // A ticket made in yard gets its issue before the
            // command returns (`docs/design/move.md`, section 5).
            Command::Ticket {
                command: TicketCommand::New(new),
            } => {
                if self
                    .config
                    .get()
                    .repos
                    .get(&new.repo)
                    .is_some_and(|repo| repo.access_only)
                {
                    return Err(CliError::Usage(format!("{} is access_only", new.repo)));
                }
                let made = match &new.host {
                    None => execute_store_on(
                        command,
                        &store,
                        &self.config.get(),
                        stdin,
                        &guard,
                        &on_base,
                    )?,
                    Some(host) => self.file_marked(&store, new, host, stdin, &guard, &on_base)?,
                };
                crate::cli::with_issue(&store, new, made, || {
                    if let Some(deploy) = store
                        .unconfirmed_deploy()
                        .map_err(|error| error.to_string())?
                    {
                        return Err(format!("{deploy} is not finished"));
                    }
                    self.lanes
                        .sync_issues(&new.repo, false, &self.shared)
                        .map_err(|error| error.to_string())
                })
            }
            Command::Ticket {
                command: TicketCommand::Ready,
            }
            | Command::Milestone {
                command: MilestoneCommand::List { .. },
            } => self.share_read(command, &store),
            _ => execute_store_on(command, &store, &self.config.get(), stdin, &guard, &on_base),
        }
    }

    pub(super) fn run_command(&self, command: &Command) -> Result<Output, CliError> {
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
            None => {
                pinned_ticket(&store, *ticket, &self.config.get())?.unwrap_or_else(|| host.clone())
            }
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

    pub(super) fn pause_command(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Pause(PauseArgs { reason, by, repo }) = command else {
            return Err(crate::cli::not_this_command(command));
        };
        let reason = super::super::pause_reason(reason.as_deref()).map_err(CliError::Usage)?;
        let actor = by.clone().unwrap_or_else(|| "admin".to_string());
        if let Some(repo) = repo {
            let repo = self.configured_repo(repo)?;
            // A repo's pause is replaced by whoever pauses it again
            // (settings.md, "A pause for one repo"); the same pause again
            // writes no post.
            let mut state = self.shared.lock();
            let same = state
                .paused_repos
                .get(&repo)
                .is_some_and(|held| held.reason == reason && held.by == actor);
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?
                .with_held_tokens(self.shared.tokens.clone());
            let line = super::super::repo_pause_line(&repo, reason.as_deref());
            state.pause_repo_stored(
                &store,
                &repo,
                actor,
                reason,
                self.clock.now(),
                (!same).then_some(line.as_str()),
            )?;
            drop(state);
            return self.status();
        }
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
        let line = super::super::pause_line(reason.as_deref());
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

    pub(super) fn resume_command(
        &self,
        command: &Command,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let Command::Resume(ResumeArgs { why, repo }) = command else {
            return Err(crate::cli::not_this_command(command));
        };
        let name = caller.actor.name();
        let role = matches!(&caller.actor, actor::Actor::Identity(identity)
            if actor::role_of(identity).is_some());
        let why = why.as_deref().map(str::trim).filter(|why| !why.is_empty());
        if let Some(repo) = repo {
            let repo = self.configured_repo(repo)?;
            // Lifts the repo's own pause only: the global one, if any,
            // still holds (settings.md, "A pause for one repo").
            let mut state = self.shared.lock();
            if let Some(held) = state.paused_repos.get(&repo).cloned() {
                let line = resume_line(&name, &held.by, role, why)?;
                let line = match line.strip_prefix("Resumed launching") {
                    Some(rest) => format!("Resumed launching for {repo}{rest}"),
                    None => line,
                };
                let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
                store.joined(|| {
                    store.action_post(&name, None, &line)?;
                    if held.by != name && self.config.get().role_names().contains(&held.by.as_str())
                    {
                        store.new_post(&crate::store::NewPost {
                            sender: name.clone(),
                            addressee: Some(held.by.clone()),
                            kind: crate::store::PostKind::Post,
                            ticket: None,
                            reply_to: None,
                            body: format!(
                                "{name} resumed the launching for {repo} you paused: {}",
                                why.unwrap_or_default()
                            ),
                        })?;
                    }
                    store.clear_repo_pause(&repo)
                })?;
                state.paused_repos.remove(&repo);
            }
            drop(state);
            return self.status();
        }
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
                        kind: crate::store::PostKind::Post,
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

    /// `repo` when it is a configured repo; otherwise a usage error naming
    /// the configured repos.
    fn configured_repo(&self, repo: &str) -> Result<String, CliError> {
        let config = self.config.get();
        if config.repos.contains_key(repo) {
            return Ok(repo.to_string());
        }
        let known: Vec<&str> = config.repos.keys().map(String::as_str).collect();
        Err(CliError::Usage(format!(
            "{repo} is not a configured repo: the repos are {}",
            known.join(", ")
        )))
    }

    /// `--reserve <owner/repo>=<n>` read: a configured repo and a count.
    fn reserve_asked(&self, asked: &str) -> Result<(String, u32), CliError> {
        let usage = || {
            CliError::Usage(format!(
                "--reserve {asked}: give <owner/repo>=<n>, as --reserve example/widgets=1"
            ))
        };
        let (repo, held) = asked.rsplit_once('=').ok_or_else(usage)?;
        let held: u32 = held.trim().parse().map_err(|_| usage())?;
        Ok((self.configured_repo(repo.trim())?, held))
    }

    /// `yard deploy start`, `status`, `stop` and `rollback`; `pick` opens no store.
    pub(super) fn deploy_command(
        &self,
        command: &crate::cli::DeployCommand,
        caller: &crate::service::actor::Actor,
    ) -> Result<Output, CliError> {
        use crate::cli::DeployCommand;
        use crate::service::deploy;
        let config = self.config.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        match command {
            DeployCommand::Start {
                sha,
                without,
                units_by_hand,
            } => {
                let asked = deploy::Start {
                    sha: sha.as_deref(),
                    without,
                    units_by_hand: *units_by_hand,
                };
                deploy::start(&config, &store, &self.shared, &*self.lanes, &asked)
            }
            DeployCommand::Status => deploy::status(&config, &store, &self.shared, &*self.clock),
            DeployCommand::Stop => deploy::stop(&config, &store, &self.shared, &caller.name()),
            DeployCommand::Rollback {
                without,
                units_by_hand,
            } => {
                let asked = deploy::Rollback {
                    without,
                    units_by_hand: *units_by_hand,
                };
                let (shared, lanes) = (&self.shared, &*self.lanes);
                deploy::rollback(&config, &store, shared, lanes, &*self.clock, &asked)
            }
            DeployCommand::Pick { .. } => Err(CliError::NeedsService("deploy pick")),
        }
    }

    pub(super) fn caps_command(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Caps(CapsArgs {
            host: on,
            lanes,
            builds,
            jobs,
            reserve,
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
        let reserve = match reserve {
            Some(asked) => Some(self.reserve_asked(asked)?),
            None => None,
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        // Only what the role set is stored: `--jobs` alone leaves the
        // host's configured lanes and builds as they are, so a later
        // change to them in the config still takes effect.
        // Checked in the transaction that stores it, so two asks at once
        // cannot each pass against the old holds.
        let asked = store.joined(|| {
            // A drain's zero holds until the deploy ends (worker.md, 9a).
            let opens = builds.is_some_and(|n| n > 0) || jobs.is_some_and(|n| n > 0);
            if opens
                && let Some(deploy) = store.deploy()?
                && deploy.step >= crate::store::DeployStep::Drain
                && deploy.caps.contains_key(on)
            {
                return Err(CliError::Deploying(super::deploying_text(&deploy.name())));
            }
            let set = store.caps(on)?.unwrap_or(crate::store::Caps {
                lanes: configured.lanes,
                builds: configured.builds,
            });
            let asked = crate::store::Caps {
                lanes: lanes.unwrap_or(set.lanes),
                builds: builds.unwrap_or(set.builds),
            };
            // The holds on a host sum to at most its lane cap, as asked now
            // (repos.md section 5, "Lanes held for a repo").
            if reserve.is_some() || lanes.is_some() {
                let mut holds = dispatcher::reserves(&store, &config, on)?;
                if let Some((repo, held)) = &reserve {
                    holds.insert(repo.clone(), *held);
                }
                let sum: u64 = holds.values().map(|n| u64::from(*n)).sum();
                if sum > u64::from(asked.lanes) {
                    return Err(CliError::Usage(format!(
                        "{on} would hold {sum} lanes for repos, more than its {} lanes",
                        asked.lanes
                    )));
                }
            }
            if lanes.is_some() || builds.is_some() {
                store.set_caps(on, asked)?;
            }
            if let Some((repo, held)) = &reserve {
                store.set_reserve(on, repo, *held)?;
            }
            match jobs {
                Some(jobs) => store.set_job_cap(on, *jobs),
                None => Ok(()),
            }?;
            Ok::<_, CliError>(asked)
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
            count(job_caps.asked),
            on = crate::config::shown_host(on)
        );
        if effective != asked || job_caps.cap != job_caps.asked {
            text.push_str(&format!(
                "; in effect lanes {}, builds {}, jobs {}: the host's ceiling",
                effective.lanes,
                effective.builds,
                count(job_caps.cap)
            ));
        }
        let holds = dispatcher::reserves(&store, &config, on)?;
        if !holds.is_empty() {
            let named: Vec<String> = holds
                .iter()
                .map(|(repo, held)| format!("{repo} {held}"))
                .collect();
            text.push_str(&format!("; reserve {}", named.join(", ")));
        }
        let value = json!({
            "host": on,
            "asked": { "lanes": asked.lanes, "builds": asked.builds, "jobs": job_caps.asked },
            "effective": { "lanes": effective.lanes, "builds": effective.builds, "jobs": job_caps.cap },
            "reserve": holds,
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
    pub(super) fn slot_command(
        &self,
        command: &SlotCommand,
        caller: &Caller,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        let scope = match &caller.token {
            super::super::actor::Presented::Valid(row) => Some(&row.scope),
            _ => None,
        };
        // The whole identity: `name` drops a role's `role:`.
        let identity = match &caller.actor {
            crate::values::authority::Actor::Identity(identity) => identity.clone(),
            other => other.name(),
        };
        let lane = super::super::slot::caller(&identity, scope, command)?;
        if let SlotCommand::Take { job, wait_ms, run } = command {
            // Held while the caller waits: no connection of its own.
            let config = self.config.get();
            return super::super::slot::take_run(
                &config,
                &self.shared.reads.under(config.clone(), &self.clock),
                &self.shared,
                lane,
                job,
                run.as_deref(),
                super::super::slot::take_wait(*wait_ms),
                gone,
            );
        }
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        match command {
            SlotCommand::Take { .. } => unreachable!("answered above"),
            SlotCommand::Waited { job, cause } => {
                super::super::slot::waited(&store, lane, job, cause)
            }
            SlotCommand::Claim { key, pid } => {
                super::super::slot::claim(&self.config.get(), &store, &self.shared, lane, key, *pid)
            }
            SlotCommand::Free { key, peak_mem_mb } => super::super::slot::free(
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

    /// The repo and host a `yard job run --slot` helper is placed on
    /// (`docs/design/harness.md`, section 1): `repo`, or the one repo the
    /// config names, on `host` when the caller names one, else on the
    /// connected host with the most free build slots that serves it and
    /// takes unmarked work. A named host that cannot run it is refused with
    /// the reason, never replaced; naming an `only_marked` host is its mark.
    pub(super) fn slot_host(
        &self,
        config: &crate::config::Config,
        repo: Option<&str>,
        host: Option<&str>,
    ) -> Result<(String, String), CliError> {
        let repo = match repo {
            Some(repo) if config.repos.contains_key(repo) => repo.to_string(),
            Some(repo) => {
                return Err(CliError::Service(format!(
                    "{repo} is not a repo in the config"
                )));
            }
            None => match config.repos.keys().collect::<Vec<_>>()[..] {
                [repo] => repo.clone(),
                _ => {
                    return Err(CliError::Service(
                        "the config names more than one repo: say which with --repo".to_string(),
                    ));
                }
            },
        };
        let shared = &self.shared;
        let store = Store::open_configured(config, self.clock.clone())?;
        let builds = |name: &str| -> Result<usize, CliError> {
            Ok(crate::dispatcher::caps(&store, config, shared, name)?.builds as usize)
        };
        if let Some(name) = host {
            let why = if !config.hosts.contains_key(name) {
                Some("is not in the config".to_string())
            } else if !crate::dispatcher::connected(config, shared, name) {
                Some("is not connected".to_string())
            } else if !crate::dispatcher::serves(config, shared, name, &repo) {
                Some(format!("does not serve {repo}"))
            } else if builds(name)? == 0 {
                Some("has no build slots".to_string())
            } else {
                None
            };
            return match why {
                Some(why) => Err(CliError::Service(format!(
                    "host {name} {why}, so the --slot helper is not started"
                ))),
                None => Ok((repo, name.to_string())),
            };
        }
        // Most free slots first; with none free, the fewest builds waiting or
        // running. The first by name wins a tie.
        let mut best = None;
        for name in config.hosts.keys() {
            if !crate::dispatcher::connected(config, shared, name)
                || !crate::dispatcher::serves(config, shared, name, &repo)
                || crate::dispatcher::only_marked(config, shared, name)
            {
                continue;
            }
            let builds = builds(name)?;
            if builds == 0 {
                continue;
            }
            let slots = shared.slots(name);
            let in_use = slots.in_use();
            let free = builds.saturating_sub(in_use);
            let waiting = if free == 0 {
                in_use + slots.queued()
            } else {
                0
            };
            let rank = (std::cmp::Reverse(free), waiting);
            if best.is_none_or(|(least, _)| rank < least) {
                best = Some((rank, name));
            }
        }
        let (_, host) = best.ok_or_else(|| {
            CliError::Service(format!(
                "no connected host with build slots builds {repo} and takes unmarked \
                     work, so a --slot helper has nowhere to run"
            ))
        })?;
        Ok((repo, host.clone()))
    }

    /// Place a `yard job run --slot` helper ([`Self::slot_host`]) and start it
    /// with `run`; the host it was placed on, and how the start went.
    fn on_slot(
        &self,
        config: &crate::config::Config,
        repo: Option<&str>,
        named: Option<&str>,
        output: bool,
        run: impl FnOnce(&crate::activations::SlotPlace<'_>) -> Result<crate::store::Helper, String>,
    ) -> Result<(String, Result<crate::store::Helper, String>), CliError> {
        let (repo, host) = self.slot_host(config, repo, named)?;
        let commit = self
            .lanes
            .base_head(&repo)
            .map_err(|error| CliError::Service(error.to_string()))?
            .ok_or_else(|| {
                CliError::Service(format!(
                    "{repo}'s base branch has no head to check out for a --slot helper"
                ))
            })?;
        let ready = |ticket| {
            self.lanes
                .slot_helper_place(&host, &repo, ticket, &commit)
                .map_err(|error| error.to_string())
        };
        let place = crate::activations::SlotPlace {
            repo: repo.clone(),
            host: host.clone(),
            ready: &ready,
            outputs: output.then_some(crate::ports::job_runner::live::OutputLimits {
                files: config.jobs.output_max_files,
                mb: config.jobs.output_max_mb,
                total_mb: config.jobs.output_total_mb,
            }),
        };
        let started = run(&place);
        Ok((host.clone(), started))
    }

    /// [`Self::execute`]'s `job run` arm, in its own frame (t-470).
    pub(super) fn job_run(
        &self,
        model: &str,
        cwd: Option<&std::path::Path>,
        slot: Option<Option<&str>>,
        edit: Option<&crate::activations::EditAsk>,
        request: &Request,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        // A plain helper runs in its role's account, so no reload changes that
        // from here until it is recorded running.
        let _accounts = (slot.is_none() && edit.is_none()).then(|| self.shared.hold_accounts());
        let config = self.config.get();
        let output = matches!(
            &request.command,
            Command::Job {
                command: JobCommand::Run { output: true, .. }
            }
        );
        let keep = matches!(
            &request.command,
            Command::Job {
                command: JobCommand::Run { keep: true, .. }
            }
        );
        let host = match &request.command {
            Command::Job {
                command: JobCommand::Run { host, .. },
            } => host.as_deref(),
            _ => None,
        };
        let named = match helper_caller(caller) {
            HelperCaller::Named(name) => Some(name),
            _ => None,
        };
        if keep && let Some(name) = &named {
            return Err(CliError::Service(format!(
                "yard job run --keep is for an activation: a job {name} runs already outlives \
                 the command. Run it without --keep"
            )));
        }
        // Edit mode is the chief's and the owner token's alone (harness.md,
        // Edit mode): an activation, a lane, any other identity and admin
        // are refused it.
        if let Some(edit) = edit {
            let Some(name) = named else {
                return Err(CliError::Service(format!(
                    "{} may not run yard job run --edit: only the chief and the owner token do",
                    caller.actor.name()
                )));
            };
            let store = Store::open_configured(&config, self.clock.clone())?
                .with_caller(&caller.actor.name());
            let jobs = self
                .lanes
                .activation_jobs()
                .map_err(|error| CliError::Service(error.to_string()))?;
            // The caller's admission comes first, so a refused caller makes
            // no worktree; git and jobs run on the same service host.
            if !crate::activations::may_run_as_caller(&config, &name) {
                return Err(CliError::Service(format!(
                    "{name} may not run yard job run --edit: only the chief and the owner token do"
                )));
            }
            let git = self
                .lanes
                .edit_git(&edit.repo)
                .map_err(|error| CliError::Service(error.to_string()))?;
            let helper = crate::activations::run_edit_helper(
                &store,
                &config,
                &*jobs,
                &*git,
                &name,
                model,
                &request.stdin,
                edit,
            )
            .map_err(CliError::Service)?;
            return Ok(Output {
                value: serde_json::to_value(&helper)?,
                text: helper.id.0.to_string(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            });
        }
        let mut store =
            Store::open_configured(&config, self.clock.clone())?.with_caller(&caller.actor.name());
        let jobs = self
            .lanes
            .activation_jobs()
            .map_err(|error| CliError::Service(error.to_string()))?;
        let mut placed = None;
        let helper = match helper_caller(caller) {
            // The chief's role token or the owner token, outside any
            // activation (t-1211): the job is the caller's.
            HelperCaller::Named(name) => match slot {
                None => crate::activations::run_caller_helper(
                    &store,
                    &config,
                    &*jobs,
                    &name,
                    model,
                    &request.stdin,
                    cwd,
                ),
                Some(repo) => {
                    // Before a host is looked for, so a refused caller is
                    // told why it is refused.
                    crate::activations::may_take_slot(&name).map_err(CliError::Service)?;
                    let (on, started) = self.on_slot(&config, repo, host, output, |place| {
                        crate::activations::run_caller_slot_helper(
                            &store,
                            &config,
                            &name,
                            place,
                            model,
                            &request.stdin,
                        )
                    })?;
                    placed = Some(on);
                    started
                }
            },
            // Otherwise only the activation behind the token starts one: a
            // lane's token carries none, and the store refuses it.
            HelperCaller::Activation(activation, role) => {
                store = store.with_activation(activation, &role);
                if let Some(repo) = slot {
                    let (on, started) = self.on_slot(&config, repo, host, output, |place| {
                        crate::activations::run_slot_helper(
                            &store,
                            &config,
                            place,
                            model,
                            &request.stdin,
                            keep,
                        )
                    })?;
                    placed = Some(on);
                    started
                } else {
                    crate::activations::run_helper(
                        &store,
                        &config,
                        &*jobs,
                        model,
                        &request.stdin,
                        cwd,
                        keep,
                    )
                }
            }
            HelperCaller::Admin | HelperCaller::None => crate::activations::run_helper(
                &store,
                &config,
                &*jobs,
                model,
                &request.stdin,
                cwd,
                keep,
            ),
        }
        .map_err(CliError::Service)?;
        let mut notes = match store.kept_commitment(helper.id)? {
            Some(commitment) => vec![format!(
                "C-{} is recorded: when job {} ends, it starts you on {} again. You can end now",
                commitment.id,
                helper.id.0,
                commitment.subject.unwrap_or_default()
            )],
            None => Vec::new(),
        };
        if let Some(host) = placed {
            notes.push(format!(
                "job {} is placed on {host}",
                helper.id.0,
                host = crate::config::shown_host(&host)
            ));
        }
        Ok(Output {
            value: serde_json::to_value(&helper)?,
            text: helper.id.0.to_string(),
            code: 0,
            raw: false,
            notes,
        })
    }

    /// [`Self::execute`]'s `job wait` arm, in its own frame (t-470).
    pub(super) fn job_wait(
        &self,
        job: i64,
        caller: &Caller,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Output, CliError> {
        let name = caller.actor.name();
        // Only the caller that started it, or admin, waits (harness.md,
        // section 1): a role's token of no activation that is not the
        // chief's is refused, as `job run` refuses it.
        let role = match helper_caller(caller) {
            HelperCaller::Named(role)
                if !crate::activations::may_run_as_caller(&self.config.get(), &role) =>
            {
                return Err(CliError::Service(format!(
                    "{name} may not wait for a helper job outside an activation: use the \
                     activation's own token"
                )));
            }
            HelperCaller::Activation(_, role) | HelperCaller::Named(role) => Some(role),
            HelperCaller::Admin => None,
            HelperCaller::None => {
                return Err(CliError::Service(format!(
                    "{name} may not wait for a helper job: only the activation, chief or owner \
                     token that started it does, or admin"
                )));
            }
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let jobs = self
            .lanes
            .activation_jobs()
            .map_err(|error| CliError::Service(error.to_string()))?;
        let helper = crate::activations::wait_helper(
            &store,
            &*jobs,
            crate::types::JobId(job),
            role.as_deref(),
            gone,
        )
        .map_err(CliError::Service)?;
        // An edit job is waited for until yardd has run its gate and pushed
        // its branch (harness.md, Edit mode).
        if let (Some(_), _) = store.job_edit(helper.id)? {
            let result = crate::activations::wait_edit(&store, helper.id, gone)
                .map_err(CliError::Service)?;
            return crate::activations::edit_output(&helper, &result).map_err(CliError::Service);
        }
        crate::activations::helper_output(&helper).map_err(CliError::Service)
    }

    /// Read the staged manifest or one manifest-listed file for an authorized caller.
    pub(super) fn job_output(
        &self,
        job: i64,
        file: Option<&str>,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        use crate::ports::job_runner::live::outputs::{Manifest, safe_output_name};
        use base64::Engine as _;
        let role = match helper_caller(caller) {
            HelperCaller::Named(role)
                if !crate::activations::may_run_as_caller(&self.config.get(), &role) =>
            {
                return Err(CliError::Service(
                    "only an activation, chief, owner or admin may read helper outputs".into(),
                ));
            }
            HelperCaller::Activation(_, role) | HelperCaller::Named(role) => Some(role),
            HelperCaller::Admin => None,
            HelperCaller::None => {
                return Err(CliError::Service(
                    "only an activation, chief, owner or admin may read helper outputs".into(),
                ));
            }
        };
        let config = self.config.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        let helper = store
            .helper(crate::types::JobId(job))
            .map_err(|error| not_a_helper(&store, job, error))?;
        if role.as_ref().is_some_and(|role| role != &helper.role) {
            return Err(CliError::Service(format!(
                "helper job {job} is {}'s",
                helper.role
            )));
        }
        let job_dir = config.jobs.state.join(&helper.key);
        let dir = job_dir.join("outputs");
        let (manifest_bytes, local) = match std::fs::read(dir.join("outputs.json")) {
            Ok(bytes) => (bytes, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::read(job_dir.join(crate::ports::job_runner::live::outputs::MANIFEST))
                {
                    Ok(bytes) => (bytes, true),
                    // No manifest is written until the job ends. Once it has
                    // ended and none is left, the outputs were either never
                    // kept or removed by retention, and this cannot tell which.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if helper.state.is_none() {
                            return Err(CliError::Service(format!(
                                "helper job {job} is still running: its outputs are listed \
                                 once it ends; `yard job wait {job}` waits for it, then \
                                 `yard job output {job}` lists them"
                            )));
                        }
                        if let Some(name) = file {
                            return Err(CliError::Service(format!(
                                "no kept output named {name:?}"
                            )));
                        }
                        return Ok(Output {
                            value: serde_json::to_value(Manifest::default())?,
                            text: format!(
                                "helper job {job} ended and its outputs are not available: \
                                 none were kept, or they were removed after output_keep_days"
                            ),
                            code: 0,
                            raw: false,
                            notes: Vec::new(),
                        });
                    }
                    Err(e) => {
                        return Err(CliError::Service(format!("helper output manifest: {e}")));
                    }
                }
            }
            Err(e) => return Err(CliError::Service(format!("helper output manifest: {e}"))),
        };
        let manifest: Manifest = serde_json::from_slice(&manifest_bytes)?;
        if let Some(name) = file {
            if !safe_output_name(name) || !manifest.kept.iter().any(|entry| entry.name == name) {
                return Err(CliError::Service(format!("no kept output named {name:?}")));
            }
            let bytes = if local {
                crate::ports::job_runner::live::outputs::read_local(&job_dir, name)
            } else {
                std::fs::read(dir.join("files").join(name))
            }
            .map_err(|e| CliError::Service(format!("helper output: {e}")))?;
            return Ok(Output {
                value: json!({"output_base64": base64::engine::general_purpose::STANDARD.encode(bytes)}),
                text: String::new(),
                code: 0,
                raw: true,
                notes: Vec::new(),
            });
        }
        let mut lines = Vec::new();
        for entry in &manifest.kept {
            lines.push(format!("{}\t{}", entry.name, entry.size));
        }
        for entry in &manifest.skipped {
            lines.push(format!("{}\t{}", entry.name, entry.reason));
        }
        // An opted-in helper that produced no files writes an empty manifest.
        let text = if lines.is_empty() {
            format!("helper job {job} ended and kept no outputs")
        } else {
            lines.join("\n")
        };
        Ok(Output {
            value: serde_json::to_value(&manifest)?,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    /// [`Self::execute`]'s `job kill` arm: cancel a helper job, for its
    /// caller or admin (harness.md, section 1).
    pub(super) fn job_kill(&self, job: i64, caller: &Caller) -> Result<Output, CliError> {
        let name = caller.actor.name();
        let (by, admin) = match helper_caller(caller) {
            HelperCaller::Activation(_, role) | HelperCaller::Named(role) => (role, false),
            HelperCaller::Admin => (name, true),
            HelperCaller::None => {
                return Err(CliError::Service(format!(
                    "{name} may not kill a helper job: only the caller that started it does, \
                     or admin"
                )));
            }
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let jobs = self
            .lanes
            .activation_jobs()
            .map_err(|error| CliError::Service(error.to_string()))?;
        let helper =
            crate::activations::cancel_helper(&store, &*jobs, crate::types::JobId(job), &by, admin)
                .map_err(CliError::Service)?;
        Ok(Output {
            value: serde_json::to_value(&helper)?,
            text: format!("cancelled helper job {job}"),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    pub(super) fn job_end(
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
            super::super::actor::Presented::Valid(row) => {
                row.scope.get("job").and_then(|job| job.as_str())
            }
            _ => None,
        };
        let handoff = store.end_job_with_form_scrub(
            lane,
            token_job,
            job,
            outcome,
            &request.stdin,
            &|form| {
                self.lanes
                    .scrub_handoff(&store, lane, job, form)
                    .map_err(|_| crate::store::StoreError::Refused {
                        ticket: lane,
                        reason: "the job's supervisor cannot scrub its handoff".into(),
                    })
            },
        )?;
        // A split's slices are held to their two parts at the form; their
        // length and any code in them are only said (descriptions.md).
        let slices = handoff.form["split"].as_array().into_iter().flatten();
        let notes: Vec<String> = slices
            .enumerate()
            .flat_map(|(n, slice)| {
                let body = slice["body"].as_str().unwrap_or_default();
                crate::ticket_body::warnings(&format!("slice {}", n + 1), body)
            })
            .collect();
        Ok(Output {
            value: serde_json::json!({
                "job": handoff.job.0,
                "handoff": handoff.id,
                "outcome": handoff.outcome,
            }),
            text: "recorded".to_string(),
            code: 0,
            raw: false,
            notes,
        })
    }

    pub(super) fn config_reload(&self, caller: &Caller) -> Result<Output, CliError> {
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let (changed, ignored) = super::super::reload::reload_with_ignored(
            &self.config,
            &store,
            &self.shared,
            &caller.actor.name(),
        )
        .map_err(|why| CliError::Service(format!("config reload: {why}")))?;
        // The reload has applied: a store that cannot be read here is said,
        // not turned into a refusal.
        let mut notes = Vec::new();
        let shadowed = crate::settings::shadowed(&self.config.get(), &store, &changed)
            .unwrap_or_else(|error| {
                notes.push(format!("could not read the set values: {error}"));
                Vec::new()
            });
        let mut value = json!({ "changed": changed, "ignored": ignored });
        if !shadowed.is_empty() {
            value["shadowed"] = shadowed
                .iter()
                .map(|(key, by)| json!({"key": key, "by": by}))
                .collect();
        }
        let mut text = super::super::reload::reloaded_text(&changed, &shadowed);
        for item in &ignored {
            text.push_str(&format!(
                "\n{}: set value ignored: {}",
                item.key, item.reason
            ));
        }
        Ok(Output {
            text,
            value,
            code: 0,
            raw: false,
            notes,
        })
    }

    pub(super) fn rented_host(
        &self,
        command: &crate::cli::HostCommand,
    ) -> Result<Output, CliError> {
        use super::super::machines::asks::Asks;
        let config = self.config.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        Asks {
            store: &store,
            config: &config,
            rental: &|name| {
                super::super::rental_for(&config, name)
                    .map(|boat| Arc::new(boat) as Arc<dyn crate::ports::rental::Rental>)
            },
            worktree: &|ticket| self.lanes.worktree_state(ticket),
            now: self.clock.now().0,
        }
        .run(command)
    }

    pub(super) fn host_forget(&self, command: &Command) -> Result<Output, CliError> {
        let Command::Host {
            command: HostCommand::Forget { host, by },
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let by = by.as_deref().unwrap_or("admin");
        let now = crate::ports::job_runner::remote::now_ms();
        let parked =
            super::super::hosts::forget(&store, &self.config.get(), &self.shared, host, by, now)
                .map_err(|reason| CliError::Service(format!("host forget {host}: {reason}")))?;
        let text = match parked.is_empty() {
            true => format!(
                "{host} forgotten; no open ticket was placed on it",
                host = crate::config::shown_host(host)
            ),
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

    pub(super) fn restart_workers(
        &self,
        command: &Command,
        caller: &Caller,
    ) -> Result<Output, CliError> {
        let Command::Restart {
            command: RestartCommand::Workers,
        } = command
        else {
            return Err(crate::cli::not_this_command(command));
        };
        let (up, down) = super::super::workers_up(&self.config.get(), &self.shared);
        let missed = super::super::restart_workers(&self.shared, &up);
        let reached: Vec<String> = up
            .iter()
            .filter(|host| !missed.contains(host))
            .cloned()
            .collect();
        let text = super::super::restart_text(&reached, &down, &missed);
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

    pub(super) fn ticket_show(
        &self,
        command: &Command,
        request: &Request,
    ) -> Result<Output, CliError> {
        let Command::Ticket {
            command: TicketCommand::Show(TicketShowArgs { ticket, .. }),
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

    pub(super) fn wait_command(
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
        let open = || {
            Store::open_configured(&self.config.get(), self.clock.clone())
                .map(|store| store.with_caller(&caller.actor.name()))
        };
        let store = open()?;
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
        let waiter = if store.unconfirmed_deploy()?.is_none() {
            Some(store.waiter_opened(for_name, addr.as_deref())?)
        } else {
            None
        };
        // No connection of its own while it waits.
        drop(store);
        let posts = wait_for_posts(
            &self.shared.reads.under(self.config.get(), &self.clock),
            &pace,
            for_name,
            *after,
            timeout.map(Duration::from_secs),
            gone,
        );
        let store = open()?;
        let output = posts.and_then(|posts| woken_output(&store, for_name, posts));
        if let Some(waiter) = waiter
            && let Err(error) = store.waiter_closed(waiter)
        {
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
    pub(super) fn mark(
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
            if let Some(why) = self.host_mark_refusal(host, &ticket) {
                return Err(CliError::Service(format!("{id} not marked: {why}")));
            }
            moving = pinned_ticket(&store, id, &self.config.get())?.filter(|placed| placed != host);
        }
        let (row, text) = match (host, moving) {
            (Some(host), Some(from)) => {
                let row = store.move_placement(id, &from, host, by, from_branch)?;
                let text = format!(
                    "{id} moved from {from} to {host} by {by}",
                    from = crate::config::shown_host(&from),
                    host = crate::config::shown_host(host)
                );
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

    /// Why `ticket` may not be marked `host:<host>`, or `None` when it may
    /// ([`dispatcher::mark_refusal`]).
    fn host_mark_refusal(&self, host: &str, ticket: &crate::store::Ticket) -> Option<String> {
        dispatcher::mark_refusal(&self.config.get(), Some(&self.shared), host, ticket)
    }

    /// `yard ticket new --host <name>`: the ticket filed and marked in one
    /// transaction, or, when the mark is refused as `yard ticket mark`
    /// refuses it, nothing filed (contracts.md, host marks).
    fn file_marked(
        &self,
        store: &Store,
        new: &crate::cli::NewArgs,
        host: &str,
        stdin: &mut dyn std::io::Read,
        guard: crate::cli::Guard<'_>,
        on_base: crate::cli::OnBase<'_>,
    ) -> Result<Output, CliError> {
        // The host as `host:<name>` or its bare name: both file the same mark.
        let host = host.strip_prefix("host:").unwrap_or(host);
        let unmarked = Command::Ticket {
            command: TicketCommand::New(crate::cli::NewArgs {
                host: None,
                ..new.clone()
            }),
        };
        let config = self.config.get();
        let ticket = store.atomically(|| {
            let made = execute_store_on(&unmarked, store, &config, stdin, guard, on_base)?;
            let id: TicketId = serde_json::from_value(made.value["id"].clone())?;
            let ticket = store.ticket(id)?;
            if let Some(why) = self.host_mark_refusal(host, &ticket) {
                return Err(CliError::Service(format!(
                    "not filed: the mark host:{host} is refused: {why}"
                )));
            }
            let by = new.by.as_deref().unwrap_or(crate::store::UNKNOWN_FILER);
            store.set_host_mark(id, Some(host), by)?;
            Ok::<_, CliError>((store.ticket(id)?, made.notes))
        })?;
        let (ticket, notes) = ticket;
        let (value, text) = crate::cli::filed_output(store, &ticket)?;
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes,
        })
    }

    /// `yard ticket mark <id> not-harness:<name>`, or with `clear` its
    /// removal (move.md section 9). A name no configured model resolves to
    /// is refused on a set, so a typo cannot hold a ticket.
    pub(super) fn mark_not_harness(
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
        if !clear && !self.config.get().carries_harness(harness) {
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
    pub(super) fn mark_run(&self, id: TicketId, clear: bool, by: &str) -> Result<Output, CliError> {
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
    pub(super) fn clear_not_harness_all(
        &self,
        mark: &str,
        repo: &str,
        by: &str,
    ) -> Result<Output, CliError> {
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
    pub(super) fn stop_lane(&self, id: TicketId, by: &str, why: &str) -> Result<Output, CliError> {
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

    pub(super) fn status(&self) -> Result<Output, CliError> {
        let (value, text) = status(&self.config.get(), &self.clock, &self.shared)?;
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    pub(super) fn status_history(&self) -> Result<Output, CliError> {
        let (mut value, mut text) =
            super::status_history::status_history(&self.config.get(), &self.clock)?;
        let (requests, request_text) = self.shared.requests.snapshot();
        let since = requests["since"].clone();
        value["requests"] = requests;
        text.push('\n');
        text.push_str(&request_text);
        let (mut cpu, cpu_text) = self.shared.work.cpu_snapshot(crate::cpu_time::own);
        cpu["since"] = since;
        value["work_cpu"] = cpu;
        text.push('\n');
        text.push_str(&cpu_text);
        Ok(Output {
            value,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    pub(super) fn settings(&self) -> Result<Output, CliError> {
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

/// The helper job `request` waits for, when `caller` is a role: an answer
/// that says how it ended is that role's read of it, and admin's is nobody's.
pub(super) fn waited_job(request: &Request, caller: &Caller) -> Option<JobId> {
    let Command::Job {
        command: JobCommand::Wait { job },
    } = &request.command
    else {
        return None;
    };
    matches!(
        helper_caller(caller),
        HelperCaller::Activation(..) | HelperCaller::Named(_)
    )
    .then_some(JobId(*job))
}

/// Who a helper job command comes from (harness.md, section 1).
enum HelperCaller {
    /// A running activation's token: its id and role.
    Activation(i64, String),
    /// The chief's role token or the owner token, of no activation: the
    /// caller a job is named for (t-1211).
    Named(String),
    Admin,
    /// Anyone else: a lane, a worker, a role that is not the chief.
    None,
}

/// Why job `job` has no helper output: what kind of job it is, and the command
/// that reads that kind (t-3448). An id no job has keeps the store's error.
fn not_a_helper(store: &Store, job: i64, error: StoreError) -> CliError {
    match store.job_placed(crate::types::JobId(job)) {
        Ok(Some((found, ..))) => {
            // A model job's session is named by its job key, not its number:
            // `session show <number>` prefers a session run with that number.
            let kind = found.kind.to_string();
            let read = match found.kind {
                crate::ports::job_runner::JobKind::Check => {
                    format!("`yard job log {job}` reads it")
                }
                _ => format!("`yard session show {}` reads its session", found.key),
            };
            CliError::Service(format!("job {job} is a {kind} job: {read}"))
        }
        _ => error.into(),
    }
}

fn helper_caller(caller: &Caller) -> HelperCaller {
    match (&caller.actor, &caller.token) {
        (actor::Actor::Admin, _) => HelperCaller::Admin,
        (actor::Actor::Identity(identity), Presented::Valid(token)) => {
            let role = actor::role_of(identity);
            match (token.activation_id, role) {
                (Some(activation), Some(role)) => {
                    HelperCaller::Activation(activation, role.to_string())
                }
                (None, Some(role)) => HelperCaller::Named(role.to_string()),
                (None, None) if identity == actor::OWNER_IDENTITY => {
                    HelperCaller::Named(identity.clone())
                }
                _ => HelperCaller::None,
            }
        }
        _ => HelperCaller::None,
    }
}
