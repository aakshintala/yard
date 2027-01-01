//! Opening the store as the config says, and the split limits an open store
//! reads from the settings in force. The store takes plain values: this file
//! turns the config and the settings into them.
//!
//! Edit it for: what a configured store is opened with, the order of an
//! opening's steps, or where a read through the store takes a set value.
//! The lock, the backup, the migrations and every transaction stay in `store`.

use super::force::{Kept, in_force_of};
use super::*;
use crate::config::store_inputs::{StoreForms, StoreHints};
use crate::ports::clock::Clock;
use crate::ports::github::redact::KnownConfig;
use crate::store::{Handoff, JobEnd, ParkRouting, PostSkill, SplitLimit};
use crate::types::TicketId;

/// The park routing of the config in force. Apart, so the config it
/// builds is on this frame's stack only when a value is set.
#[inline(never)]
fn routed(config: &Config, store: &Store) -> Result<ParkRouting, StoreError> {
    Ok(in_force(config, store)?.park_routing())
}

/// The `split_lines` of `repo` in `config`, or the default.
fn split_lines_of(config: &Config, repo: &str) -> u32 {
    config
        .repos
        .get(repo)
        .map_or(crate::values::constants::DEFAULT_SPLIT_LINES, |repo| {
            repo.split_lines
        })
}

/// Application-owned configured opening and settings-dependent Store operations.
/// Import this trait alongside Store when using these methods.
pub trait StoreConfig {
    fn open_configured(config: &Config, clock: Arc<dyn Clock>) -> Result<Store, StoreError>;
    fn open_marking_migration(config: &Config, clock: Arc<dyn Clock>) -> Result<Store, StoreError>;
    #[doc(hidden)]
    fn open_configured_then(
        config: &Config,
        clock: Arc<dyn Clock>,
        migrated: impl FnOnce(&Store) -> Result<(), StoreError>,
    ) -> Result<Store, StoreError>;
    fn start_yardd_run(&self) -> Result<(), StoreError>;
    fn opened_with(&self) -> Option<Arc<Config>>;
    /// What a post asking for the skills `names` stores of each, by the
    /// config this store was opened with; why it is refused otherwise.
    fn skills_for_post(&self, names: &[String]) -> Result<Vec<PostSkill>, String>;
    fn split_lines(&self, repo: &str) -> Result<u32, StoreError>;
    fn split_pending(&self, ticket: TicketId) -> Result<bool, StoreError>;
    fn end_job_with_form_scrub(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
        scrub: &dyn Fn(&str) -> Result<String, StoreError>,
    ) -> Result<Handoff, StoreError>;
    fn end_job_with_form(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
    ) -> Result<Handoff, StoreError>;
}

impl StoreConfig for Store {
    fn skills_for_post(&self, names: &[String]) -> Result<Vec<PostSkill>, String> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        match self.opened_with() {
            Some(config) => crate::skills::attach(&config, names),
            None => Err("no [skills] is set up, so a post takes no skill".to_string()),
        }
    }

    fn start_yardd_run(&self) -> Result<(), StoreError> {
        self.start_yardd_run_of(crate::values::constants::VERSION)
    }
    /// The store at the database the config names, backed up to the directory
    /// it names before a migration: how `yardd` and the CLI open the live
    /// store.
    fn open_configured(config: &Config, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        Store::open_configured_then(config, clock, |_| Ok(()))
    }

    /// [`Store::open_configured`], with `migrated` run once the schema is
    /// this build's and before anything else reads or writes the store.
    fn open_configured_then(
        config: &Config,
        clock: Arc<dyn Clock>,
        migrated: impl FnOnce(&Store) -> Result<(), StoreError>,
    ) -> Result<Store, StoreError> {
        // The roles go in before a migration runs: no setting `yard set`
        // stores adds or removes one, so the config alone names them.
        let store = Store::open_shared(
            &config.database,
            clock,
            &config.service.backup_dir,
            config.role_names().into_iter().map(String::from).collect(),
        )?
        .with_access_only(
            config
                .repos
                .iter()
                .filter(|(_, repo)| repo.access_only)
                .map(|(name, _)| name.clone())
                .collect(),
        );
        migrated(&store)?;
        store
            .kept_by_opener(|kept: &mut Kept| kept.file = Some(crate::config::shared_copy(config)));
        // Who gets each alert, as `yard set` left it
        // (`docs/design/settings.md`).
        let routing = match store.settings()?.iter().any(|row| row.ignored.is_none()) {
            false => config.park_routing(),
            true => routed(config, &store)?,
        };
        let store = store
            .try_with_routing(routing)?
            .with_chief(config.chief())
            .with_environment_hints(config)
            .with_forms(config)
            .with_redactor(crate::values::redact::Known::from_config(config))
            .with_tools_repo(config.tools.as_ref().map(|tools| tools.repo.clone()))
            .with_quota(config.quota.clone())
            .with_once_days(config.owner.once_days)
            // Until a caller that hears the workers says otherwise, a host
            // that runs through a worker is taken to take only marked
            // tickets, as `dispatcher::only_marked` takes one not heard from.
            .with_only_marked(
                config
                    .hosts
                    .keys()
                    .filter(|host| config.remote(host))
                    .cloned()
                    .collect(),
            )
            .with_local_hosts(
                config
                    .hosts
                    .keys()
                    .filter(|host| !config.remote(host))
                    .cloned()
                    .collect(),
            );
        store.settle_opening(&config.milestones())?;
        Ok(store)
    }

    /// [`Store::open_configured`] as `yardd` starts: while it runs a pending
    /// migration, or fills the kept ticket state again because another version
    /// of the fold kept it, the file `migrating` stands beside the store, so
    /// that the deploy helper waits for it and not for a `yardd` that hangs
    /// (`docs/design/worker.md`, section 9a). Called before the socket opens.
    /// Only this open fills the state: a command's leaves it as it is.
    fn open_marking_migration(config: &Config, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        crate::store::marking(&config.database, || {
            Store::open_configured_then(config, clock, |store| {
                let started = std::time::Instant::now();
                let filled = store.fill_states()?;
                if filled > 0 {
                    eprintln!(
                        "yardd: filled the kept state of {filled} tickets in {} ms",
                        started.elapsed().as_millis()
                    );
                }
                Ok(())
            })
        })
    }

    /// The file a configured store was opened with.
    fn opened_with(&self) -> Option<Arc<Config>> {
        self.kept_by_opener(|kept: &mut Kept| kept.file.clone())
    }

    /// The `split_lines` in force for `repo`, or the default.
    fn split_lines(&self, repo: &str) -> Result<u32, StoreError> {
        match self.opened_with() {
            Some(file) => Ok(split_lines_of(&*in_force_shared(&file, self)?, repo)),
            None => Ok(self.held_split_lines(repo)),
        }
    }

    /// Whether the ticket's newest questions pass asked questions with no
    /// estimate, or one over `split_lines`, and no split: once they are answered the
    /// pass runs again, and the size check with it.
    fn split_pending(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let Some(handoff) = self.newest_handoff_of(ticket, "questions")? else {
            return Ok(false);
        };
        let limit = self.split_lines(&self.ticket(ticket)?.repo)?;
        Ok(crate::store::lacks_split(&handoff.form, limit) && !self.is_slice(ticket)?)
    }

    /// `yard job end`, as `Store::end_job_within` records or refuses it, a
    /// questions form held to the `split_lines` in force. The store says
    /// which settings its transaction read, and takes a limit only for those,
    /// so one set meanwhile is never missed.
    fn end_job_with_form(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
    ) -> Result<Handoff, StoreError> {
        self.end_job_with_form_scrub(lane, token_job, key, outcome, form_text, &|form| {
            Ok(form.to_owned())
        })
    }

    fn end_job_with_form_scrub(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
        scrub: &dyn Fn(&str) -> Result<String, StoreError>,
    ) -> Result<Handoff, StoreError> {
        let file = self.opened_with();
        let mut limit = match file {
            Some(_) => SplitLimit::Unread,
            None => SplitLimit::Held,
        };
        loop {
            match self
                .end_job_within_scrub(lane, token_job, key, outcome, form_text, &limit, scrub)?
            {
                JobEnd::Ended(handoff) => return Ok(handoff),
                JobEnd::NeedsSplitLimit { repo, settings } => {
                    let read = settings.as_ref().ok().cloned();
                    let lines = match &file {
                        Some(file) => split_lines_of(&*in_force_of(file, self, settings)?, &repo),
                        None => self.held_split_lines(&repo),
                    };
                    limit = SplitLimit::Read {
                        repo,
                        settings: read,
                        lines,
                    };
                }
            }
        }
    }
}
