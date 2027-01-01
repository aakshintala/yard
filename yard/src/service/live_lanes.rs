//! [`LiveLanes`], the real adapters a pass runs with.

use crate::StoreConfig;
use crate::ports::github::redact::RedactorConfig;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cli::{LivePorts, live_job_runner, live_ports as direct_ports};
use crate::conductor::{ConductorError, MainSince, Report};
use crate::config::Config;
use crate::dispatcher::{self, MainRun};
use crate::ports::PortError;
use crate::ports::clock::SystemClock;
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::ports::git::remote::RemoteGit;
use crate::ports::github::live::TokenCache;
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::github::{BaseCi, Check, GitHub};
use crate::ports::job_runner::live::LiveJobRunner;
use crate::ports::job_runner::remote::{LaneToken, RemoteJobRunner, ReviewRouter, Workers};
use crate::ports::job_runner::{JobHandle, JobKind, JobRunner, Usage};
use crate::ports::rental::Rental;
use crate::store::{EventRow, Store, StoreError};
use crate::types::TicketId;

use tokens::LaneTokens;

use super::*;

mod pick_policy;

pub(super) mod sync_idle;

#[cfg(test)]
mod sync_measure;

/// The real adapters, built per pass for the ticket's repo.
pub(crate) struct LiveLanes {
    pub(crate) config: crate::config::Live,
    /// The `yard` binary the job runner starts supervisors with.
    pub(crate) yard: PathBuf,
    /// The workers' connections. A host with a `worker_token` runs its jobs
    /// through its worker; any other host in this process.
    pub(crate) workers: Arc<Workers>,
    /// The GitHub tokens, kept across passes and main reads.
    pub(crate) tokens: TokenCache,
    /// The lane tokens issued to remote workers' jobs and git calls.
    pub(crate) lane_tokens: LaneTokens,
}

impl Lanes for LiveLanes {
    fn scrub_handoff(
        &self,
        store: &Store,
        ticket: TicketId,
        key: &str,
        form: &str,
    ) -> Result<String, PortError> {
        let store_error = |_: StoreError| PortError::Failed {
            port: "job_runner",
            message: "cannot route the job's handoff".into(),
        };
        let repo = store.ticket(ticket).map_err(store_error)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)
            .map_err(store_error)?;
        let host = ticket_host(store, &self.config.get(), ticket).map_err(store_error)?;
        let lanes = self.jobs(&host, live.jobs)?;
        let routed = ReviewRouter {
            lanes: &*lanes,
            review: self
                .review_jobs(&self.config.get(), &repo)
                .map_err(store_error)?,
            store,
        };
        routed.scrub_handoff(key, form)
    }
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        // The conductor's claims are held to the host marks as the workers
        // say now which hosts take only marked tickets.
        // The whole pass runs on the config in force as it starts.
        // The values in force now: this pass's first jobs start on them. A
        // `yard set` meanwhile is the next job's: each launch reads them
        // again, and a job already running keeps what it started with
        // (`docs/design/settings.md`).
        self.pass_through(ticket, shared, None, &|jobs| Box::new(jobs))
    }

    fn free_ended_checks(&self, shared: &Shared) -> Result<(), ServiceError> {
        let config = self.config.get();
        let held = |host: &&String| !shared.slots(host).numbers().is_empty();
        let hosts: Vec<&String> = config.hosts.keys().filter(held).collect();
        if hosts.is_empty() {
            return Ok(());
        }
        let store = Store::open(&config.database, Arc::new(SystemClock))?;
        let running = shared.lock().running.clone();
        for host in hosts {
            let slots = shared.slots(host);
            for job in store.unfinished_jobs_placed_on(host)? {
                let Some(handle) = job.handle.map(JobHandle) else {
                    continue;
                };
                if job.kind != JobKind::Check
                    || running.contains(&job.ticket)
                    || !slots.holds_build(&job.key)
                {
                    continue;
                }
                let repo = store.ticket(job.ticket)?.repo;
                if !config.repos.contains_key(&repo) {
                    continue;
                }
                let freed = live_ports(&config, &self.yard, Some(&repo), &self.tokens)
                    .map_err(ConductorError::from)
                    .and_then(|live| {
                        let jobs = self.jobs(host, live.jobs)?;
                        Ok(slots.free_ended_check(&*jobs, &job.key, &handle)?)
                    });
                // One host or check that cannot be read holds back no other.
                if let Err(error) = freed {
                    eprintln!("yardd: reading whether check {} ended: {error}", job.key);
                }
            }
        }
        Ok(())
    }

    fn stop_jobs(
        &self,
        ticket: TicketId,
        keys: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), ServiceError> {
        // yardd opened the store configured, which migrated it with a copy
        // first; the plain open only refuses a store with a migration pending.
        let store = Store::open(&self.config.get().database, Arc::new(SystemClock))?;
        self.stop_on_machines(&store, ticket, keys, shared)?;
        let repo = store.ticket(ticket)?.repo;
        // With its repo gone the ticket is only closing (t-1776): each job
        // is stopped where it was placed, not on the ticket's host.
        if !self.config.get().repos.contains_key(&repo) {
            return self.stop_where_placed(&store, &repo, ticket, keys, shared);
        }
        let host = &ticket_host(&store, &self.config.get(), ticket)?;
        // A retry can name a job that ended since the failed stop. Its
        // execution host still owns any slot left to release.
        for key in keys.unwrap_or_default() {
            if store
                .job_host(key)?
                .as_deref()
                .is_some_and(|job_host| job_host != host)
            {
                return self.stop_where_placed(&store, &repo, ticket, keys, shared);
            }
        }
        for job in store.unfinished_jobs(ticket)? {
            if keys.is_none_or(|keys| keys.contains(&job.key))
                && store
                    .job_host(&job.key)?
                    .as_deref()
                    .is_some_and(|job_host| job_host != host)
            {
                return self.stop_where_placed(&store, &repo, ticket, keys, shared);
            }
        }
        let jobs = self.jobs(
            host,
            live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?.jobs,
        )?;
        let routed = ReviewRouter {
            lanes: &*jobs,
            review: self.review_jobs(&self.config.get(), &repo)?,
            store: &store,
        };
        stop_jobs(&store, host, shared, &routed, ticket, keys)
    }

    fn move_ports(&self, repo: &str) -> Result<MovePorts, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok((Box::new(live.git), Box::new(live.code_host)))
    }

    fn edit_git(&self, repo: &str) -> Result<Box<dyn Git>, ConductorError> {
        Ok(self.git_on(&self.config.get().service.host, repo)?)
    }

    fn ticket_open_prs(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::types::PrNumber>>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(Some(
            live.code_host
                .open_prs(repo, "")?
                .into_iter()
                .map(|pr| pr.number)
                .collect(),
        ))
    }

    fn ticket_pr_state(
        &self,
        repo: &str,
        pr: crate::types::PrNumber,
    ) -> Result<Option<crate::ports::github::PrState>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(Some(live.code_host.pr_state(repo, pr)?))
    }

    fn ticket_pr_snapshot(
        &self,
        repo: &str,
        pr: crate::types::PrNumber,
    ) -> Result<Option<crate::ports::github::PrSnapshot>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(Some(live.code_host.fetch_pr(repo, pr)?))
    }

    fn main_since(
        &self,
        repo: &str,
        shas: &[&str],
        counted: &[String],
    ) -> Result<Vec<MainSince>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(crate::conductor::main_since(
            &live.code_host,
            repo,
            shas,
            counted,
        )?)
    }

    fn workflow_run(
        &self,
        repo: &str,
        run: i64,
    ) -> Result<Option<crate::ports::github::WorkflowRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.workflow_run(repo, run)?)
    }

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.releases(repo)?)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.commit_contains(repo, tag, commit)?)
    }

    fn main_reading(&self, repo: &str) -> crate::ports::github::MainReading {
        match live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens) {
            Ok(live) => live.code_host.main_reading(repo),
            Err(error) => {
                let error = PortError::Failed {
                    port: "github",
                    message: error.to_string(),
                };
                crate::ports::github::MainReading {
                    head: Err(error.clone()),
                    ci: Err(error.clone()),
                    failed: Err(error.clone()),
                    finished: Err(error),
                }
            }
        }
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.base_ci(repo)?)
    }

    fn main_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.base_finished_run(repo)?)
    }

    fn main_failed(&self, repo: &str) -> Result<Vec<Check>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.base_failed(repo)?)
    }

    fn main_run_from(
        &self,
        repo: &str,
        counted: &[String],
        filed: &dispatcher::Filed<'_>,
        reading: &crate::ports::github::MainReading,
    ) -> Result<Option<MainRun>, ConductorError> {
        let Some(head) = reading.head.clone()? else {
            return Ok(None);
        };
        let failed = reading.failed.clone()?;
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(dispatcher::read_main_run_at(
            &live.code_host,
            repo,
            counted,
            filed,
            head,
            failed,
        )?)
    }

    fn main_run(
        &self,
        repo: &str,
        counted: &[String],
        filed: &dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(dispatcher::read_main_run(
            &live.code_host,
            repo,
            counted,
            filed,
        )?)
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.allows_auto_merge(repo)?)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.workflow_runs(repo, workflow, branch)?)
    }

    fn hand_verdicts(
        &self,
        store: &crate::store::Store,
        settings: &crate::conductor::settings::Settings<'_>,
        repo: &str,
    ) -> Result<Vec<crate::conductor::HandVerdict>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        crate::conductor::hand_verdicts(store, &live.code_host, settings, repo)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.code_host.run_jobs(repo, run)?)
    }

    fn remove_worktree(&self, host: &str, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        self.git_on(host, repo)?
            .remove_worktree(repo, ticket)
            .map(|_| ())
    }

    fn remove_scratch_checkout(
        &self,
        host: &str,
        repo: &str,
        ticket: TicketId,
    ) -> Result<(), PortError> {
        let git = self.git_on(host, repo)?;
        git.remove_scratch_checkout(repo, ticket)
    }

    fn sync_issues(&self, repo: &str, poll: bool, shared: &Shared) -> Result<(), ConductorError> {
        let config = self.config.get();
        if config
            .repos
            .get(repo)
            .is_none_or(|settings| settings.access_only)
        {
            return Ok(());
        }
        let idle = {
            let mut all = shared
                .issue_sync_idle
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            all.entry(repo.to_string()).or_default().clone()
        };
        sync_idle::Idle::run_shared(
            &idle,
            poll,
            |gate| {
                if !gate.holds(&config) {
                    Store::open_configured(&config, Arc::new(SystemClock))?
                        .mark_every_issue(repo)?;
                }
                gate.observe(config)
                    .map_err(|error| ConductorError::from(StoreError::from(error)))
            },
            || {
                let access_only = || {
                    self.config
                        .get()
                        .repos
                        .get(repo)
                        .is_none_or(|settings| settings.access_only)
                };
                if access_only() {
                    return Ok(false);
                }
                let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
                    .with_held_tokens(self.tokens.clone());
                let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
                let store = &store;
                let issued =
                    move |word: &str| !matches!(store.token_by_hash(&actor::hash(word)), Ok(None));
                let redactor = Redactor::from_config(&self.config.get(), Box::new(issued));
                let github = Redacting {
                    code_host: &live.code_host,
                    redactor: &redactor,
                    failed: &|| store.remover_failed(),
                };
                let clean = |text: &str| github.clean(text);
                if poll {
                    shared.polling(repo, |go_on| {
                        crate::sync::poll(store, &self.config.get(), &github, repo, &clean, &|| {
                            !access_only() && go_on()
                        })
                    })?;
                }
                if access_only() {
                    return Ok(false);
                }
                crate::sync::publish(store, &self.config.get(), &github, repo, &clean)?;
                // After the issues are written, so a milestone one of them made is
                // there to close. A poll is paced, so only it looks again for a
                // milestone GitHub did not have.
                shared.retiring(repo, |told| {
                    if access_only() {
                        return Ok(());
                    }
                    crate::sync::retire_milestones(store, &github, repo, told, poll)
                })?;
                Ok(store.issues_wanted(repo)?.is_empty())
            },
        )
    }

    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
        rewritten: bool,
    ) -> Result<Vec<EventRow>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone());
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        // The worktree is on the ticket's host: read it through that host's
        // worker when the host has one.
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git: Box<dyn Git> = match store.forgotten_placement(ticket)? {
            Some(_) => Box::new(live.git),
            None => self.git(&host, live.git)?,
        };
        crate::conductor::adopt(&store, &*git, &live.code_host, ticket, by, note, rewritten)
    }

    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.exists_on_base(repo, path)?)
    }

    fn base_dir(
        &self,
        repo: &str,
        dir: &str,
    ) -> Result<Vec<crate::ports::git::DirFile>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.base_dir(repo, dir)?)
    }

    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.commit_on_base(repo, commit)?)
    }

    fn paths_between(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.paths_between(repo, from, to, paths)?)
    }

    fn branch_head(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<crate::types::CommitSha>, ConductorError> {
        let base = self
            .config
            .get()
            .repos
            .get(repo)
            .map(|served| served.base_branch.clone())
            .ok_or_else(|| {
                ConductorError::Port(PortError::Failed {
                    port: "github",
                    message: format!("{repo} is not a repo yard serves"),
                })
            })?;
        let github = crate::cli::live_github(&self.config.get(), &base, &self.tokens)?;
        Ok(github.branch_head(repo, branch)?)
    }

    fn harness_gap(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
    ) -> Option<bool> {
        // The gap reads the list, the host's refusals and the marks only.
        self.pick_via(store, ticket, host, kind, tier, &Default::default(), false)
            .map(|pick| pick.harness_gap)
    }

    fn pick(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick_via(store, ticket, host, kind, tier, quota, true)
    }

    fn fit_pick(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
    ) -> Option<crate::ports::job_runner::Pick> {
        self.pick_via(store, ticket, host, kind, tier, quota, false)
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        let failed = |error: StoreError| PortError::Failed {
            port: "job_runner",
            message: error.to_string(),
        };
        let runner = |host: &str| {
            let live =
                live_ports(&self.config.get(), &self.yard, None, &self.tokens).map_err(failed)?;
            self.jobs(host, live.jobs)
        };
        // Roles need the owner's harness login and folders, even when this
        // host's lanes use a confined worker. Never select the lane runner.
        let config = self.config.get();
        let live = live_ports(&config, &self.yard, None, &self.tokens).map_err(failed)?;
        let send_mid_run = crate::config::Host::sends_mid_run(&config, &config.service.host);
        let own = live
            .jobs
            .with_send_mid_run(send_mid_run)
            .with_test_threads(crate::config::Host::test_threads_of(
                &config,
                &config.service.host,
            ))
            .with_build_threads(crate::config::Host::build_threads_of(
                &config,
                &config.service.host,
            ));
        // The jobs of a role with an account of its own go to that account's
        // runner (roles.md section 7).
        let roles = Store::open_configured(&config, Arc::new(SystemClock)).map_err(failed)?;
        let home: Box<dyn JobRunner> = Box::new(crate::ports::job_runner::role::RoleRouter {
            home: own,
            send_mid_run,
            accounts: crate::ports::job_runner::role::accounts(&config),
            role_of: Box::new(move |key| roles.role_of_job(key).map_err(failed)),
            remote: {
                let config = config.clone();
                let routes =
                    Store::open_configured(&config, Arc::new(SystemClock)).map_err(failed)?;
                Box::new(move |key| crate::activations::remote_role(&routes, &config, key))
            },
            workers: Some(self.workers.clone()),
        });
        // A `--slot` helper runs on the host it was placed on, so every call
        // about it goes there (harness.md, section 1). An edit job runs on
        // the service host, whose worker's account owns its worktree
        // (harness.md, Edit mode).
        let store =
            Store::open_configured(&self.config.get(), Arc::new(SystemClock)).map_err(failed)?;
        let helpers = store.running_slot_helpers().map_err(failed)?;
        let service_host = &config.service.host;
        if helpers.is_empty() && !config.remote(service_host) {
            return Ok(home);
        }
        let mut placed = Vec::new();
        for helper in helpers {
            placed.push((helper.key, runner(&helper.host)?));
        }
        let edits = match config.remote(service_host) {
            true => Some(crate::ports::job_runner::placed::EditRoute {
                is_edit: Box::new(move |key| store.is_edit_job(key).map_err(failed)),
                runner: runner(service_host)?,
            }),
            false => None,
        };
        Ok(Box::new(crate::ports::job_runner::placed::PlacedRouter {
            home,
            placed,
            edits,
        }))
    }

    fn slot_helper_place(
        &self,
        host: &str,
        repo: &str,
        ticket: TicketId,
        commit: &crate::types::CommitSha,
    ) -> Result<(std::path::PathBuf, Box<dyn JobRunner>), PortError> {
        let worktree = self
            .git_on(host, repo)?
            .scratch_checkout(repo, ticket, commit)?
            .ok_or_else(|| PortError::Failed {
                port: "git",
                message: format!("{repo}'s remote does not hold {commit}"),
            })?;
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens).map_err(
            |error| PortError::Failed {
                port: "job_runner",
                message: error.to_string(),
            },
        )?;
        Ok((worktree.path, self.jobs(host, live.jobs)?))
    }

    fn base_head(&self, repo: &str) -> Result<Option<crate::types::CommitSha>, PortError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens).map_err(
            |error| PortError::Failed {
                port: "github",
                message: error.to_string(),
            },
        )?;
        live.code_host.base_head(repo)
    }

    fn worktree_state(
        &self,
        ticket: TicketId,
    ) -> Result<Option<crate::ports::git::WorktreeState>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self.git(&host, live.git)?.state(&repo, ticket)?)
    }

    fn pushed_paths(&self, ticket: TicketId, source: &str) -> Result<Vec<String>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git = self.git(&host, live.git)?;
        if git.state(&repo, ticket)?.is_none() {
            return Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: format!("{ticket} has no worktree"),
            }));
        }
        Ok(git.pushed_paths(&git.worktree(&repo, ticket)?, source)?)
    }

    fn head_holds(
        &self,
        repo: &str,
        commit: &crate::types::CommitSha,
        head: &crate::types::CommitSha,
    ) -> Result<bool, ConductorError> {
        let live = live_ports(&self.config.get(), &self.yard, Some(repo), &self.tokens)?;
        Ok(live.git.clone_holds(repo, commit, head)?)
    }

    fn delete_closed(&self, ticket: TicketId) -> Result<(), ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self.git(&host, live.git)?.delete_closed(&repo, ticket)?)
    }

    fn send_durable(
        &self,
        ticket: Option<TicketId>,
        job: &crate::ports::job_runner::JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        if ticket.is_none() {
            self.activation_jobs()?.send_durable(job, delivery, text)
        } else {
            self.send(ticket, job, text)
        }
    }

    fn send(
        &self,
        ticket: Option<TicketId>,
        job: &crate::ports::job_runner::JobHandle,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        let store_error = |error: StoreError| PortError::Failed {
            port: "job_runner",
            message: error.to_string(),
        };
        let Some(ticket) = ticket else {
            return self.activation_jobs()?.send(job, text);
        };
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))
            .map_err(store_error)?
            .with_held_tokens(self.tokens.clone());
        let repo = store.ticket(ticket).map_err(store_error)?.repo;
        let host = ticket_host(&store, &self.config.get(), ticket).map_err(store_error)?;
        let at_review = crate::ports::job_runner::remote::at_review_worker(&store, &job.0);
        // The worker can take long to answer, and the connection would hold
        // its own parsed copy of the schema until then (t-3530).
        drop(store);
        // A review job on the review worker is reached there.
        if at_review {
            return self
                .review_jobs(&self.config.get(), &repo)
                .map_err(store_error)?
                .send(job, text);
        }
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)
            .map_err(store_error)?;
        self.jobs(&host, live.jobs)?.send(job, text)
    }

    fn clear_build(
        &self,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<crate::ports::git::ClearedPath>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        Ok(self
            .git(&host, live.git)?
            .clear_build(&repo, ticket, paths)?)
    }

    fn recover_denial(
        &self,
        host: &str,
        session: &str,
        stored: serde_json::Value,
        rules: serde_json::Value,
    ) -> Result<serde_json::Value, ConductorError> {
        use crate::worker::protocol::Message;
        known(&self.config.get(), host)?;
        if self.config.get().remote(host) {
            let connection = self
                .workers
                .get(host)
                .ok_or_else(|| PortError::HostDown { host: host.into() })?;
            let reply = connection.call(|id| Message::RecoverDenial {
                id,
                session: session.into(),
                stored,
                rules,
            })?;
            match reply {
                Message::Reply { ok, .. } => Ok(ok),
                _ => Err(PortError::Failed {
                    port: "job_runner",
                    message: "the host gave an unexpected recovery reply".into(),
                }
                .into()),
            }
        } else {
            let stored = serde_json::from_value(stored).map_err(|_| PortError::Failed {
                port: "job_runner",
                message: "invalid stored call evidence".into(),
            })?;
            let rules = serde_json::from_value(rules).map_err(|_| PortError::Failed {
                port: "job_runner",
                message: "invalid session log rules".into(),
            })?;
            let home = std::env::var_os("HOME").ok_or_else(|| PortError::Failed {
                port: "job_runner",
                message: "the lane home is unavailable".into(),
            })?;
            let secrets = live_ports(&self.config.get(), &self.yard, None, &self.tokens)?
                .jobs
                .output_secrets_checked()
                .map_err(|_| PortError::Failed {
                    port: "job_runner",
                    message: "the current secret inventory is unavailable".into(),
                })?;
            let call = crate::session_log::recover::transcript(
                &PathBuf::from(home).join(".claude/projects"),
                session,
                &stored,
                &rules,
                secrets,
            )
            .map_err(|why| PortError::Failed {
                port: "job_runner",
                message: why.into(),
            })?;
            serde_json::to_value(call).map_err(|_| {
                PortError::Failed {
                    port: "job_runner",
                    message: "cannot encode recovery".into(),
                }
                .into()
            })
        }
    }

    fn park_bundle(
        &self,
        ticket: TicketId,
        outgoing: crate::ports::git::live::bundle::Outgoing,
    ) -> Result<Option<crate::ports::git::live::bundle::Bundled>, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        // As `adopt` reads it: on the ticket's host, through its worker when
        // it has one; a ticket `yard host forget` took is on this box.
        let host = ticket_host(&store, &self.config.get(), ticket)?;
        let git: Box<dyn Git> = match store.forgotten_placement(ticket)? {
            Some(_) => Box::new(live.git),
            None => self.git(&host, live.git)?,
        };
        Ok(git.park_bundle(&repo, ticket, outgoing)?)
    }

    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<crate::cli::JobStop, ConductorError> {
        let store = Store::open_configured(&self.config.get(), Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone());
        if store.check_machine_run(key)?.is_some() {
            let rental = check_machines::rental_of(&self.config.get());
            check_machines::stop(rental.as_ref().map(|r| r as &dyn Rental), &store, key)?;
            return Ok(crate::cli::JobStop::Stopped);
        }
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config.get(), &self.yard, Some(&repo), &self.tokens)?;
        let host = store
            .job_host(key)?
            .unwrap_or(ticket_host(&store, &self.config.get(), ticket)?);
        let lane_jobs = self.jobs(&host, live.jobs)?;
        let jobs = ReviewRouter {
            lanes: &*lane_jobs,
            review: self.review_jobs(&self.config.get(), &repo)?,
            store: &store,
        };
        // Asked before the stop, which leaves a worker a tombstone under the
        // key. A job launched on this host that it does not have is gone
        // (t-857); one not launched yet may be launching, and one sent to the
        // review worker runs there.
        let job = store
            .unfinished_jobs(ticket)?
            .into_iter()
            .find(|job| job.key == key);
        let launched_here = match &job {
            Some(job) => {
                (job.handle.is_some() || !store.is_claimed(ticket)?)
                    && !store.job_to_review_worker(job.id)?
            }
            None => false,
        };
        let gone = launched_here && (jobs.find(key)?.is_none() || jobs.supervisor_gone(key));
        if let Err(error) = jobs.stop(key) {
            // Confirmed gone before the stop: a dir that went under it is no
            // reason to fail (t-888).
            if !gone {
                return Err(error.into());
            }
        }
        Ok(match gone {
            true => crate::cli::JobStop::Gone(format!("{host} has no such job")),
            false => crate::cli::JobStop::Stopped,
        })
    }
}

/// How a store yardd opens reads a remote branch's head, through `lanes`
/// (`Lanes::branch_head`), to release a `workflow_edit` park.
pub(crate) fn branch_heads(lanes: Arc<dyn Lanes>) -> crate::store::BranchHeads {
    Arc::new(move |repo: &str, branch: &str| {
        lanes
            .branch_head(repo, branch)
            .map_err(|error| format!("the remote branch {branch} was not read: {error}"))
    })
}

/// The host a ticket's jobs run on: the one its `placed` names, else
/// `[service] host`.
pub(crate) fn ticket_host(
    store: &Store,
    config: &Config,
    ticket: TicketId,
) -> Result<String, StoreError> {
    Ok(store
        .placed_on(ticket)?
        .unwrap_or_else(|| config.service.host.clone()))
}

/// A host not in `[hosts]` is down, never this process: a ticket placed on
/// one waits, and nothing of it runs or stops here.
pub(super) fn known(config: &Config, host: &str) -> Result<(), PortError> {
    match config.hosts.contains_key(host) {
        true => Ok(()),
        false => Err(PortError::HostDown {
            host: host.to_string(),
        }),
    }
}

/// A ticket's lane token, issued under its live claim; `None` while it has
/// none. A store that cannot be opened, or a token that cannot be issued, is
/// an error, so the launch it was for does not start without one.
pub(crate) fn lane_token_from(config: &Config, tokens: &LaneTokens) -> LaneToken {
    let (config, tokens) = (crate::config::shared_copy(config), tokens.clone());
    Arc::new(move |ticket| {
        let store = Store::open_configured(&config, Arc::new(SystemClock)).map_err(|error| {
            PortError::Failed {
                port: "lane token",
                message: format!("no token for {ticket}: {error}"),
            }
        })?;
        tokens.for_ticket(&store, ticket)
    })
}

/// Read the current reopen count for every worker Git request.
pub(crate) fn reopen_count_from(
    config: &Config,
) -> Arc<dyn Fn(TicketId) -> Result<u64, PortError> + Send + Sync> {
    let config = crate::config::shared_copy(config);
    Arc::new(move |ticket| {
        let store = Store::open_configured(&config, Arc::new(SystemClock)).map_err(|error| {
            PortError::Failed {
                port: "git",
                message: error.to_string(),
            }
        })?;
        store
            .reopen_count(ticket)
            .map_err(|error| PortError::Failed {
                port: "git",
                message: error.to_string(),
            })
    })
}

/// [`direct_ports`] for `yardd`, whose jobs get a lane token and so end
/// through `yard job end`.
pub(super) fn live_ports(
    config: &Config,
    yard: &Path,
    repo: Option<&str>,
    tokens: &TokenCache,
) -> Result<LivePorts, StoreError> {
    let live = direct_ports(config, yard, repo, tokens)?;
    Ok(LivePorts {
        jobs: live.jobs.through_tool(),
        ..live
    })
}

impl LiveLanes {
    /// Stop `ticket`'s checks that run on check machines, before its jobs on
    /// hosts: no host has them. One that would not stop is tried again.
    fn stop_on_machines(
        &self,
        store: &Store,
        ticket: TicketId,
        keys: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), ServiceError> {
        let config = self.config.get();
        let rental = check_machines::rental_of(&config);
        check_machines::stop_ticket(
            rental.as_ref().map(|rental| rental as &dyn Rental),
            store,
            ticket,
            &|key| keys.is_none_or(|keys| keys.iter().any(|wanted| wanted == key)),
            &mut |key| {
                store.end_job_unfenced(key, pass::STOPPED, (None, Usage::default()))?;
                shared.stopped(key);
                Ok(())
            },
            &mut |key, error| {
                eprintln!("yardd: stopping {key} on its check machine: {error}");
                let error = PortError::Failed {
                    port: "check machine",
                    message: error.to_string(),
                };
                let host = &config.service.host;
                shared.stop_failed(key.to_string(), ticket, host, &error, store.now());
            },
        )?;
        Ok(())
    }

    /// The git of `host` for `repo`, with no lane token: the ticket is no
    /// longer this host's.
    fn git_on(&self, host: &str, repo: &str) -> Result<Box<dyn Git>, PortError> {
        let config = self.config.get();
        known(&config, host)?;
        let live = live_ports(&config, &self.yard, Some(repo), &self.tokens).map_err(|error| {
            PortError::Failed {
                port: "git",
                message: error.to_string(),
            }
        })?;
        // The ticket is no longer this host's, so its call carries no lane
        // token, as the removals at a worker's registration do.
        let git: Box<dyn Git> = match config.remote(host) {
            true => Box::new(RemoteGit {
                workers: self.workers.clone(),
                host: host.to_string(),
                main: live.git.main.clone(),
                lane_token: crate::ports::job_runner::remote::no_lane_token(),
                reopens: reopen_count_from(&config),
                home: live.git.clone(),
            }),
            false => Box::new(live.git),
        };
        Ok(git)
    }

    /// The ticket's git: its host's worker's when the ticket runs there,
    /// else `live`'s, in this process. A ticket `yard host forget` took from
    /// its host runs here, on the box's own clone, where its worktree is not.
    fn pass_git(
        &self,
        store: &Store,
        config: &Config,
        host: &str,
        ticket: TicketId,
        live: LiveGit,
    ) -> Result<Box<dyn Git>, ConductorError> {
        let forgotten = store.forgotten_placement(ticket)?.is_some();
        Ok(match config.remote(host) && !forgotten {
            true => Box::new(RemoteGit {
                workers: self.workers.clone(),
                host: host.to_string(),
                main: live.main.clone(),
                lane_token: self.lane_token(),
                reopens: reopen_count_from(&self.config.get()),
                home: live,
            }),
            false => Box::new(live),
        })
    }
}

impl LiveLanes {
    /// The pick on `host`'s own job runner, or through the router the passes
    /// launch by when `by_trust`: a review the review worker serves is then
    /// judged on its list. Fit is the host's alone (models.md M6).
    #[allow(clippy::too_many_arguments)] // the pick's question, and the store to read it from
    fn pick_via(
        &self,
        store: &Store,
        ticket: TicketId,
        host: &str,
        kind: crate::ports::job_runner::JobKind,
        tier: crate::types::Tier,
        quota: &crate::ports::job_runner::QuotaView,
        by_trust: bool,
    ) -> Option<crate::ports::job_runner::Pick> {
        crate::dispatcher::counts::picked();
        let ticket = store.ticket(ticket).ok()?;
        // The lists in force, stored values over the file: a `yard set`
        // that frees a host-fit or quota wait is seen by this pick.
        let config = crate::settings::in_force_shared(&self.config.get(), store).ok()?;
        let runner = pick_policy::runner(&config, &self.yard, &ticket.repo);
        let jobs = self.jobs(host, runner.clone()).ok()?;
        let routed = match by_trust {
            true => Some(ReviewRouter {
                lanes: &*jobs,
                review: self.review_policy(&ticket.repo, runner),
                store,
            }),
            false => None,
        };
        let jobs = match &routed {
            Some(routed) => routed as &dyn JobRunner,
            None => &*jobs,
        };
        let spec = crate::ports::job_runner::JobSpec {
            edit: false,
            models: None,
            command: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            worktree: std::path::PathBuf::new(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            not_harness: ticket.not_harness,
            quota: quota.clone(),
            head: None,
            builds: None,
            token: None,
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        jobs.pick(&spec)
    }

    /// The store a pass writes through. Role activations use yardd's local
    /// runner, independently of the confined lane worker's connection.
    pub(super) fn pass_store(&self, config: &Config, shared: &Shared) -> Result<Store, StoreError> {
        let store = Store::open_configured(config, Arc::new(SystemClock))?
            .with_held_tokens(self.tokens.clone())
            .with_only_marked(dispatcher::only_marked_hosts(config, shared));
        store.set_runner_up(true);
        Ok(store)
    }

    /// A pass as yardd starts it: the config in force (the file with the
    /// set values over it) is resolved once, then the ports are made and the
    /// pass run on it. `ports` stands in for the live GitHub and git, so a
    /// test runs this very path over fakes; `None` makes the live ones.
    pub(crate) fn pass_through(
        &self,
        ticket: TicketId,
        shared: &Shared,
        ports: Option<(&dyn GitHub, &dyn Git)>,
        local: &dyn Fn(LiveJobRunner) -> Box<dyn JobRunner>,
    ) -> Result<Report, ConductorError> {
        let file = self.config.get();
        let store = self.pass_store(&file, shared)?;
        let repo = store.ticket(ticket)?.repo;
        let config = &*crate::settings::in_force_shared(&file, &store)?;
        let host = &shared.host_of(ticket, config);
        match ports {
            Some((github, git)) => self.pass_on(
                &store, &file, config, ticket, shared, &repo, host, github, git, local,
            ),
            None => {
                let live = self.pass_ports(config, &repo, host)?;
                let github = live.code_host;
                let git = self.pass_git(&store, config, host, ticket, live.git)?;
                self.pass_on(
                    &store, &file, config, ticket, shared, &repo, host, &github, &*git, local,
                )
            }
        }
    }

    /// The pass over `ticket` once its store, git and GitHub are made:
    /// each job and check starts on a runner built again from the config
    /// then in force. `local` wraps the runner a local start uses, so a
    /// test can watch what it is ordered to run.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pass_on(
        &self,
        store: &Store,
        file: &Arc<Config>,
        config: &Config,
        ticket: TicketId,
        shared: &Shared,
        repo: &str,
        host: &str,
        github: &dyn GitHub,
        git: &dyn Git,
        local: &dyn Fn(LiveJobRunner) -> Box<dyn JobRunner>,
    ) -> Result<Report, ConductorError> {
        // A ticket `yard host forget` took from its host runs here, on the
        // box's own clone, where its worktree is not.
        let forgotten = store.forgotten_placement(ticket)?.is_some();
        let remote = config.remote(host) && !forgotten;
        // Each job and check starts on the config file in force then, with
        // the set values over it, not the one the pass began with; a running
        // job keeps its own.
        let build = |file: &Config| -> Result<Box<dyn JobRunner>, ConductorError> {
            let now = crate::settings::in_force(file, store)?;
            let live = self.pass_ports(&now, repo, host)?;
            let jobs = live.jobs;
            Ok(match remote {
                true => Box::new(RemoteJobRunner {
                    workers: self.workers.clone(),
                    host: host.to_owned(),
                    lane_token: self.lane_token(),
                    policy: jobs,
                    review: None,
                    order_review: None,
                    send_mid_run: crate::config::Host::sends_mid_run(&now, host),
                }),
                false => local(jobs),
            })
        };
        let fresh = FreshJobs::new(&self.config, &build, file.clone())?.waking(&shared.wake);
        let jobs: &dyn JobRunner = &fresh;
        // Routed by the store at each launch, so a `trust-on` during the
        // pass takes effect without ending it.
        let build_review = |file: &Config| -> Result<Box<dyn JobRunner>, ConductorError> {
            let now = crate::settings::in_force(file, store)?;
            Ok(Box::new(self.review_jobs(&now, repo)?))
        };
        let review =
            FreshJobs::new(&self.config, &build_review, file.clone())?.waking(&shared.wake);
        let routed = ReviewRouter {
            lanes: jobs,
            review,
            store,
        };
        let jobs = &routed as &dyn JobRunner;
        let ports = Ports {
            store,
            code_host: github,
            jobs,
            git,
        };
        // A host check runs on its own host, through that host's worker,
        // and only while the worker answers (repos.md section 2).
        let other = |other: &str| -> Result<pass::OnHost, PortError> {
            let now = self.config.get();
            if !dispatcher::connected(&now, shared, other) {
                return Err(PortError::HostDown {
                    host: other.to_string(),
                });
            }
            let live = self
                .pass_ports(&now, repo, other)
                .map_err(|error| match error {
                    ConductorError::Port(port) => port,
                    error => PortError::Failed {
                        port: "yardd",
                        message: error.to_string(),
                    },
                })?;
            Ok((self.git(other, live.git)?, self.jobs(other, live.jobs)?))
        };
        run_pass_reaching(
            ports,
            config,
            Some(&self.config),
            shared,
            host,
            ticket,
            Some(&other),
        )
    }

    /// The ports a pass of a `repo` ticket on `host` runs with, under
    /// `config`: its job runner runs the repo's `check` as `config` gives it.
    pub(super) fn pass_ports(
        &self,
        config: &Config,
        repo: &str,
        host: &str,
    ) -> Result<LivePorts, ConductorError> {
        let mut live = live_ports(config, &self.yard, Some(repo), &self.tokens)?;
        known(config, host)?;
        live.jobs = live
            .jobs
            .with_send_mid_run(crate::config::Host::sends_mid_run(config, host))
            .with_test_threads(crate::config::Host::test_threads_of(config, host))
            .with_build_threads(crate::config::Host::build_threads_of(config, host));
        Ok(live)
    }

    fn lane_token(&self) -> LaneToken {
        lane_token_from(&self.config.get(), &self.lane_tokens)
    }

    /// The review worker's runner for `repo`'s review, behaviour and verify
    /// jobs (identities.md ticket 6). A [`ReviewRouter`] uses it from
    /// `yard review trust-on` on, and not before.
    pub(super) fn review_jobs(
        &self,
        config: &Config,
        repo: &str,
    ) -> Result<RemoteJobRunner, StoreError> {
        Ok(self.review_policy(
            repo,
            live_job_runner(config, &self.yard, Some(repo)).through_tool(),
        ))
    }

    /// Route a shared pick policy using the review worker's current connection.
    fn review_policy(&self, repo: &str, policy: LiveJobRunner) -> RemoteJobRunner {
        RemoteJobRunner {
            workers: self.workers.clone(),
            host: crate::store::REVIEW_WORKER.to_string(),
            lane_token: crate::ports::job_runner::remote::no_lane_token(),
            policy,
            review: Some(repo.to_string()),
            order_review: Some(crate::ports::job_runner::remote::order_review_in(
                &self.config.get(),
            )),
            send_mid_run: true,
        }
    }

    /// `host`'s git: its worker's when it has a `worker_token`, since its
    /// worktrees are on its machine, otherwise `live`, in this process.
    pub(super) fn git(&self, host: &str, live: LiveGit) -> Result<Box<dyn Git>, PortError> {
        known(&self.config.get(), host)?;
        Ok(match self.config.get().remote(host) {
            true => Box::new(RemoteGit {
                workers: self.workers.clone(),
                host: host.to_string(),
                main: live.main.clone(),
                lane_token: self.lane_token(),
                reopens: reopen_count_from(&self.config.get()),
                home: live,
            }),
            false => Box::new(live),
        })
    }

    /// `host`'s job runner: its worker's when it has a `worker_token`,
    /// otherwise `live`, in this process.
    pub(super) fn jobs(
        &self,
        host: &str,
        live: LiveJobRunner,
    ) -> Result<Box<dyn JobRunner>, PortError> {
        known(&self.config.get(), host)?;
        let host = &host.to_string();
        Ok(match self.config.get().remote(host) {
            true => Box::new(RemoteJobRunner {
                workers: self.workers.clone(),
                host: host.clone(),
                lane_token: self.lane_token(),
                policy: live,
                review: None,
                order_review: None,
                send_mid_run: crate::config::Host::sends_mid_run(&self.config.get(), host),
            }),
            false => Box::new(
                live.with_send_mid_run(crate::config::Host::sends_mid_run(
                    &self.config.get(),
                    host,
                ))
                .with_test_threads(crate::config::Host::test_threads_of(
                    &self.config.get(),
                    host,
                ))
                .with_build_threads(crate::config::Host::build_threads_of(
                    &self.config.get(),
                    host,
                )),
            ),
        })
    }
}
