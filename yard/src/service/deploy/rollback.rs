//! `yard deploy rollback` (docs/design/worker.md, section 9a): what it refuses
//! beyond `checks.rs`, and its record, which [`super::Engine`] then runs by a
//! deploy's steps.
//!
//! Holds: which build is the one before, and the refusal when a migration ran
//! since the last deploy, with the store's copy it names.
//!
//! Edit it for: What a rollback goes back to or refuses.

use std::path::Path;

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::service::{Lanes, Shared};
use crate::store::{Deploy, Store, copy_schema, pre_migration_copy_time};
use crate::types::Timestamp;

use super::checks::Checks;
use super::start::output;

/// What `yard deploy rollback` was given.
pub struct Rollback<'a> {
    /// The hosts to leave out.
    pub without: &'a [String],
    /// Whether the hand step for changed units is done.
    pub units_by_hand: bool,
}

/// Record a rollback to the build before at its first step, or refuse it with
/// nothing recorded.
pub fn rollback(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lanes: &dyn Lanes,
    clock: &dyn Clock,
    asked: &Rollback,
) -> Result<Output, CliError> {
    let checks = Checks {
        command: "rollback",
        config,
        store,
        shared,
        lanes,
        without: asked.without,
        units_by_hand: asked.units_by_hand,
    };
    checks.ready()?;
    let running = shared.helpers.build();
    let last = store.last_kept_deploy()?.filter(|deploy| {
        running
            .as_deref()
            .is_some_and(|build| deploy.commit.starts_with(build))
    });
    let Some(last) = last else {
        return Err(checks.refused(
            "no deploy put in the build that runs, so yardd cannot tell whether a migration ran \
             since: use the hand steps of deploy/INSTALL.md, Upgrade",
        ));
    };
    if last.schema_before != Some(store.schema()?) {
        let copy = copy_of(&config.service.backup_dir, &last, clock.now());
        return Err(checks.refused(format!(
            "a migration ran since {} started, and the build before refuses a store that has it. \
             {copy}. Going back needs that copy put back by hand, which loses every record made \
             since: deploy/INSTALL.md, Upgrade",
            last.name()
        )));
    }
    let before = shared
        .helpers
        .build_before()
        .map_err(|error| {
            checks.refused(format!(
                "the update helper on yardd's host does not say which build was before: {error}"
            ))
        })?
        .ok_or_else(|| {
            checks.refused("the update helper on yardd's host keeps no build from before this one")
        })?;
    let sha = before.commit;
    // A rollback must work without `[service] own_repo`: a build from before
    // that key refuses a config that holds it.
    checks.units(config.own_repo(), running.as_deref(), &sha)?;
    // A host's fallback fetches, so keep the repo the deploy before began
    // with when the config names none.
    let own_repo = config.own_repo().or(last.own_repo.as_deref());
    let deploy = checks.begin(&sha, own_repo, Store::begin_rollback)?;
    let text = format!(
        "{} started, a rollback to {sha}\n`yard deploy status` shows its steps",
        deploy.name()
    );
    let value = json!({
        "deploy": deploy.name(), "sha": sha, "without": deploy.without, "rollback": true,
    });
    Ok(output(value, text))
}

/// The copy of the store in `dir` from before the first migration since
/// `last` started, and its age at `now`, in words: the first made while `last`
/// ran that holds the schema `last` started with, else the newest such made
/// since. Any other is from after that migration, which the copy's name does
/// not always show: it has only the last migration in name order.
fn copy_of(dir: &Path, last: &Deploy, now: Timestamp) -> String {
    let none =
        || "yardd's copy of the store from before it is not in `[service] backup_dir`".to_string();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return none();
    };
    // A copy's name has whole seconds.
    let from = last.started_at.0.div_euclid(1000) * 1000;
    let to = last.confirmed_at.map_or(i64::MAX, |at| at.0);
    let (mut during, mut since): (Vec<_>, Vec<_>) = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let at = pre_migration_copy_time(&name)?.0;
            (at >= from).then_some((at, name))
        })
        .partition(|(at, _)| *at <= to);
    during.sort_unstable();
    since.sort_unstable();
    let unmigrated = |name: &str| match copy_schema(&dir.join(name)) {
        Ok(schema) => last.schema_before.as_ref() == Some(&schema),
        Err(error) => {
            eprintln!("yardd: the schema of the store's copy {name} does not read: {error}");
            false
        }
    };
    during
        .into_iter()
        .find(|(_, name)| unmigrated(name))
        .or_else(|| since.into_iter().rev().find(|(_, name)| unmigrated(name)))
        .map_or_else(none, |(at, name)| {
            format!(
                "yardd's copy of the store from before it is {name}, in `[service] backup_dir`, \
                 made {} ago",
                age(now.0.saturating_sub(at))
            )
        })
}

/// `ms` in its largest whole unit.
fn age(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    let (count, unit) = match minutes {
        0..60 => (minutes, "minute"),
        60..2880 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    let many = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{many}")
}

#[cfg(test)]
mod tests {
    use super::age;

    #[test]
    fn an_age_is_in_its_largest_whole_unit() {
        let minute = 60_000;
        for (ms, said) in [
            (-1, "0 minutes"),
            (minute, "1 minute"),
            (59 * minute, "59 minutes"),
            (60 * minute, "1 hour"),
            (47 * 60 * minute, "47 hours"),
            (48 * 60 * minute, "2 days"),
        ] {
            assert_eq!(age(ms), said);
        }
    }
}
