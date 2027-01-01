//! `yard config reload` (`docs/design/settings.md`, "`yard config
//! reload`"): `yardd` reads its config file again and puts it in force in
//! one step, with no restart.
//!
//! Holds: The config in force (`Live`), which every component of `yardd` reads
//! at each use; `yard config reload` and its `config.reloaded` record
//! (`docs/design/settings.md`).
//!
//! Edit it for: What a reload checks, refuses or records.

#[cfg(test)]
use crate::StoreConfig;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use super::Shared;
use crate::config::{Config, Live, live::changed_keys};
use crate::ports::job_runner::role;
use crate::store::{Store, StoreError};

/// The keys that cannot change while `yardd` runs: what it opened or bound
/// at start. `github` is the `[github]` table being there or not: a change
/// inside it can be reloaded.
pub(crate) const FIXED: [&str; 6] = [
    "database",
    "service.socket",
    "service.worker_listen",
    "console.listen",
    "console.time_zone",
    "github",
];

/// One reload at a time: two would each compare against the same file.
static RELOADING: Mutex<()> = Mutex::new(());

/// Read the file the config in force was loaded from, check it as a start
/// checks it, and put it in force; `config.reloaded` is appended, naming the
/// keys that changed, as `by`. Returns those keys. Refused, changing
/// nothing, when the file fails to load or to pass a start's checks, and
/// when it changes a key of [`FIXED`].
#[cfg(test)]
pub(crate) fn reload(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
) -> Result<Vec<String>, String> {
    reload_with_ignored(live, store, shared, by).map(|(changed, _)| changed)
}

/// Reload and return the newly ignored set values as well as changed keys.
pub(crate) fn reload_with_ignored(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
) -> Result<(Vec<String>, Vec<crate::settings::NewlyIgnored>), String> {
    reload_held_with_ignored(&hold(), live, store, shared, by)
}

/// The one-reload-at-a-time lock. A caller that changes the config's files
/// holds it from before the change to after its reload, so no other reload
/// reads the files half changed.
pub(super) fn hold() -> MutexGuard<'static, ()> {
    RELOADING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// [`reload`], for a caller that holds [`hold`]'s guard.
pub(super) fn reload_held(
    held: &MutexGuard<'static, ()>,
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
) -> Result<Vec<String>, String> {
    reload_held_with_ignored(held, live, store, shared, by).map(|(changed, _)| changed)
}

fn reload_held_with_ignored(
    _held: &MutexGuard<'static, ()>,
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
) -> Result<(Vec<String>, Vec<crate::settings::NewlyIgnored>), String> {
    reload_held_checked(_held, live, store, shared, by, Config::check_mac_home_here)
}

fn reload_held_checked(
    _held: &MutexGuard<'static, ()>,
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    check_mac_home: impl FnOnce(&Config) -> Result<(), String>,
) -> Result<(Vec<String>, Vec<crate::settings::NewlyIgnored>), String> {
    let old = live.get();
    let path = old
        .source
        .clone()
        .ok_or("yardd's config was not read from a file, so there is none to read again")?;
    let (new, file) = Config::load_with_file(&path).map_err(|error| error.to_string())?;
    check_mac_home(&new)?;
    // SAFETY: geteuid has no preconditions.
    new.check_daemon_role_uid(unsafe { libc::geteuid() })?;
    let fixed = fixed_changed(&old, &new);
    if !fixed.is_empty() {
        return Err(format!(
            "{} changes {}, which cannot change while yardd runs: restart yardd to change it",
            path.display(),
            fixed.join(", ")
        ));
    }
    // No session or plain helper starts between this look and the replace.
    let _accounts = shared.change_accounts();
    accounts_free(&old, &new, store).map_err(|why| format!("{} {why}", path.display()))?;
    let keys = checked(&new, store)?;
    // The stored `yard set` values are checked against the new file as a
    // start checks them: each one it no longer allows (a model it no longer
    // holds) is not used, and `setting.ignored` says so once.
    let (_, ignored) =
        crate::settings::at_start_with_ignored(&new, store).map_err(|error| error.to_string())?;
    let changed = changed_keys(&live.file(), &file);
    store
        .record_config_reloaded(by, &changed, &new.role_names())
        .map_err(|error| error.to_string())?;
    store
        .resume_activations()
        .map_err(|error| error.to_string())?;
    // A role added under an id another role shows as its name has it.
    store
        .free_role_ids(&new.role_names())
        .map_err(|error| error.to_string())?;
    // Worker pinning follows `[tools]` in the file now in force.
    shared.workers.set_pinning(new.tools.is_some());
    live.replace(new, file);
    // After the replace: a fill that ends in between already asks it.
    shared.pages.reloaded(&live.get());
    shared.lock().keys = keys;
    // The next tick takes the new config at once (pipeline.md, "Tick
    // cadence").
    shared.wake.raise();
    shared.skills_wake.raise();
    Ok((changed, ignored))
}

/// Refuse a role's change of account, or of its runner, while one of its
/// sessions or plain helpers runs: it runs in the account it started in. The
/// role's account on another host counts for the work placed there
/// (role-machines.md section 2). A `--slot` helper runs on its lane host
/// whatever the account (roles.md section 7).
fn accounts_free(old: &Config, new: &Config, store: &Store) -> Result<(), String> {
    let (before, after) = (role::accounts(old), role::accounts(new));
    let moved_hosts = remote_accounts_changed(old, new);
    if before == after && moved_hosts.is_empty() {
        return Ok(());
    }
    // Whether the work of `role` by `activation` runs in a changed account.
    let moved = |role: &str, activation: Option<i64>| -> Result<bool, StoreError> {
        if before.get(role) != after.get(role) {
            return Ok(true);
        }
        let (Some(hosts), Some(activation)) = (moved_hosts.get(role), activation) else {
            return Ok(false);
        };
        let host = match store.role_route(activation)? {
            Some(saved) => saved.placement.host,
            None => store.activation_placement(activation)?.host,
        };
        Ok(hosts.contains(&host.as_str()))
    };
    let running = || -> Result<Vec<String>, StoreError> {
        let mut named = Vec::new();
        for row in store.running_activations()? {
            if moved(&row.role, Some(row.id))? {
                named.push(format!("activation A-{} of {}", row.id, row.role));
            }
        }
        for (id, role) in store.running_plain_helpers()? {
            let parent = store.routed_activation(&store.helper(id)?.key)?;
            if moved(&role, parent.map(|row| row.id))? {
                named.push(format!("helper job {} of {role}", id.0));
            }
        }
        Ok(named)
    };
    let named = running().map_err(|error| error.to_string())?;
    if named.is_empty() {
        return Ok(());
    }
    Err(format!(
        "changes the account of a role that has work running: {}. Reload once it ended",
        named.join(", ")
    ))
}

/// By role, the other hosts whose account, uid or runner `new` changes or
/// drops. The policy digest is no part of a job's route, so it may change
/// under a running one.
fn remote_accounts_changed<'a>(
    old: &'a Config,
    new: &'a Config,
) -> BTreeMap<&'a str, Vec<&'a str>> {
    let after = new.role_machines();
    let mut changed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (role, machines) in old.role_machines() {
        for (host, was) in machines {
            let kept = after
                .get(role)
                .and_then(|machines| machines.get(host))
                .is_some_and(|now| {
                    (&now.account, now.uid, &now.runner) == (&was.account, was.uid, &was.runner)
                });
            if !kept {
                changed.entry(role).or_default().push(host);
            }
        }
    }
    changed
}

/// What a start checks of the file alone, after its load: its time zone,
/// the places it names, its keys and tokens, and review trust. Returns the keys loaded.
fn checked(config: &Config, store: &Store) -> Result<Vec<String>, String> {
    crate::store::cards::check_zone(
        config
            .console
            .as_ref()
            .and_then(|console| console.time_zone.as_deref()),
    )?;
    super::check_install(config).map_err(|error| error.to_string())?;
    // As a start checks the console's passkey relying party: a reload must
    // not leave passkeys quietly off.
    if let Some(console) = &config.console {
        crate::service::console::relying_party(console)?;
    }
    let keys = super::load_keys(config)?;
    super::workers::check_tokens(config, store)?;
    if store.review_trusted().map_err(|error| error.to_string())?
        && let Some(why) = config.review_trust_refusal()
    {
        return Err(why);
    }
    Ok(keys)
}

/// The keys of [`FIXED`] whose values differ between `old` and `new`.
fn fixed_changed(old: &Config, new: &Config) -> Vec<&'static str> {
    let listen = |config: &Config| config.console.as_ref().map(|console| console.listen);
    // The process's zone is set once, at start, before any thread runs.
    let zone = |config: &Config| {
        config
            .console
            .as_ref()
            .and_then(|console| console.time_zone.clone())
    };
    [
        old.database != new.database,
        old.service.socket != new.service.socket,
        old.service.worker_listen != new.service.worker_listen,
        listen(old) != listen(new),
        zone(old) != zone(new),
        old.github.is_some() != new.github.is_some(),
    ]
    .into_iter()
    .zip(FIXED)
    .filter_map(|(differs, key)| differs.then_some(key))
    .collect()
}

/// What `yard config reload` prints: the file's changed keys, then each
/// set value that still wins over one of them, with its setter.
pub(crate) fn reloaded_text(changed: &[String], shadowed: &[(String, String)]) -> String {
    let mut text = match changed.is_empty() {
        true => "config reloaded: no key changed".to_string(),
        false => format!("config reloaded: {} changed", changed.join(", ")),
    };
    for (key, by) in shadowed {
        text.push_str(&format!(
            "\n{key}: the file changed, but the value set by {by} is still in force"
        ));
    }
    text
}

#[cfg(test)]
mod cpu_tests;

#[cfg(test)]
mod lock_tests;

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::cli::Command;
    use crate::service::actor::Actor;
    use crate::service::authz;
    use crate::service::server::{Request, Response, Server};
    use crate::testing::TempDir;

    /// Write `dir/yard.toml`: the example config with its briefs found,
    /// as `edit` changes it.
    pub(crate) fn write(dir: &Path, edit: impl Fn(String) -> String) -> PathBuf {
        let own = crate::config::testing::own_roles;
        write_from(dir, crate::config::testing::full("yard.db"), |text| {
            own(&edit(text))
        })
    }

    /// [`write`], from the config text `base` with `edit` alone to change it.
    pub(crate) fn write_from(dir: &Path, base: String, edit: impl Fn(String) -> String) -> PathBuf {
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = base.replacen("\"briefs\"", &format!("{briefs:?}"), 1);
        let text = text + &crate::config::testing::authority(dir);
        let path = dir.join("yard.toml");
        std::fs::write(&path, edit(text)).unwrap();
        path
    }

    /// The config in force, loaded from `path` as `yardd` loads it.
    pub(crate) fn live(path: &Path) -> Live {
        let (config, file) = Config::load_with_file(path).unwrap();
        Live::loaded(config, file)
    }

    fn command() -> Command {
        Command::Config {
            command: crate::cli::ConfigCommand::Reload,
        }
    }

    pub(crate) fn server(live: &Live) -> Server {
        // Real yardd opens its store before serving requests. The deploy
        // preflight reads that existing store without creating or changing it.
        Store::open_configured(&live.get(), Arc::new(crate::ports::clock::SystemClock)).unwrap();
        struct NoLanes;
        impl super::super::Lanes for NoLanes {
            fn pass(
                &self,
                _: crate::types::TicketId,
                _: &Shared,
            ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
                unreachable!("no pass")
            }
            fn main_ci(
                &self,
                _: &str,
            ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError>
            {
                unreachable!("no main")
            }
            fn adopt(
                &self,
                _: crate::types::TicketId,
                _: &str,
                _: &str,
                _: bool,
            ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
                unreachable!("no adoption")
            }
        }
        Server {
            config: live.clone(),
            clock: Arc::new(crate::ports::clock::SystemClock),
            lanes: Arc::new(NoLanes),
            shared: Arc::new(Shared::new(1)),
            request_timeout: Duration::from_secs(1),
            response_timeout: Duration::from_secs(1),
        }
    }

    /// Run `yard config reload` as admin.
    pub(crate) fn reload(server: &Server) -> Response {
        server.answer(&Request {
            command: command(),
            stdin: String::new(),
            token: None,
        })
    }

    fn reloads(live: &Live) -> Vec<serde_json::Value> {
        let clock = Arc::new(crate::ports::clock::SystemClock);
        Store::open_configured(&live.get(), clock)
            .unwrap()
            .config_reloads()
            .unwrap()
    }

    #[test]
    fn mac_home_refusals_leave_the_running_config_untouched() {
        let dir = TempDir::new("reload", "mac-home");
        let base = crate::config::testing::full("yard.db")
            .replace(
                "key_path = \"keys/agents.pem\"",
                "key_credential = \"agents.pem\"",
            )
            .replace(
                "key_path = \"keys/reviewer.pem\"",
                "key_credential = \"reviewer.pem\"",
            )
            .replacen(
                "[hosts.lane-host]\n",
                "[hosts.lane-host]\nworker_token = \"token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            )
            + "\n[harness.grok]\nprogram = \"grok\"\nmodels = [\"grok-\"]\n";
        let path = write_from(&dir, base.clone(), |text| {
            crate::config::testing::own_roles(&text)
        });
        let live = live(&path);
        let original = live.get();
        original.check_mac_home("macos", true).unwrap();
        let store =
            Store::open_configured(&original, Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let shared = Shared::new(1);
        let cases = [
            (
                "activations = false",
                "activations = true",
                "[roles.surveyor] account",
            ),
            (
                "activations = false",
                "activations = true\naccount = \"yard\"",
                "[roles.surveyor] account",
            ),
            ("worker_token = \"token\"\n", "", "worker_token"),
            (
                "\nkey_credential = \"agents.pem\"",
                "\nkey_path = \"agents.pem\"",
                "[github.agents] key_path",
            ),
            (
                "\nkey_credential = \"reviewer.pem\"",
                "\nkey_path = \"reviewer.pem\"",
                "[github.reviewer] key_path",
            ),
            (
                "activations = false",
                "activations = true\naccount = \"yard-role-surveyor\"\nmodel = { model = \"grok-x\", family = \"family-a\" }",
                "grok",
            ),
        ];
        for (from, to, expected) in cases {
            write_from(&dir, base.clone(), |text| {
                crate::config::testing::own_roles(&text.replacen(from, to, 1))
            });
            let (candidate, _) = Config::load_with_file(&path).unwrap();
            assert!(
                candidate
                    .check_mac_home("macos", true)
                    .unwrap_err()
                    .contains(expected)
            );
            let error = super::reload_held_checked(
                &super::hold(),
                &live,
                &store,
                &shared,
                "admin",
                |config| config.check_mac_home("macos", true),
            )
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert_eq!(*live.get(), *original);
        }
        write_from(&dir, base.clone(), |text| {
            crate::config::testing::own_roles(&text)
                .replace(
                    "[roles.surveyor]\nactivations = false",
                    "[roles.surveyor]\nactivations = true\naccount = \"yard-role-shared\"",
                )
                .replace(
                    "[roles.flywheel]\nactivations = false",
                    "[roles.flywheel]\nactivations = true\naccount = \"yard-role-shared\"",
                )
        });
        let error =
            super::reload_held_checked(&super::hold(), &live, &store, &shared, "admin", |config| {
                config.check_mac_home("macos", true)
            })
            .unwrap_err();
        assert!(error.contains("[roles.surveyor] account"), "{error}");
        assert!(error.contains("[roles.flywheel] account"), "{error}");
        assert_eq!(*live.get(), *original);
    }

    #[test]
    fn a_reload_puts_a_changed_file_in_force_and_names_its_keys_but_no_value() {
        let dir = TempDir::new("reload", "applies");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        // Held by a component across the reload: it sees the new file.
        let held = live.clone();
        match reload(&server) {
            Response::Ok(output) => {
                assert_eq!(output.value, json!({"changed": [], "ignored": []}));
                assert_eq!(output.text, "config reloaded: no key changed");
            }
            Response::Error(error) => panic!("{error}"),
        }
        write(&dir, |text| {
            text.replacen("alert_after_minutes = 30", "alert_after_minutes = 7", 1)
                .replacen("check = \"cargo test\"", "check = \"make verify\"", 1)
        });
        let keys = json!([
            "repos.\"example/widgets\".check",
            "waits.alert_after_minutes"
        ]);
        match reload(&server) {
            Response::Ok(output) => {
                assert_eq!(output.value, json!({ "changed": keys, "ignored": [] }));
                assert!(!output.text.contains("make verify"), "{}", output.text);
            }
            Response::Error(error) => panic!("{error}"),
        }
        let config = held.get();
        assert_eq!(config.waits.alert_after_minutes, 7);
        assert_eq!(config.repos["example/widgets"].check, "make verify");
        let reloads = reloads(&live);
        let roles = json!(["surveyor", "flywheel", "switchyard"]);
        assert_eq!(
            reloads,
            [
                json!({"by": "admin", "changed": [], "roles": roles}),
                json!({"by": "admin", "changed": keys, "roles": roles})
            ]
        );
        assert!(!format!("{reloads:?}").contains("make verify"));
    }

    /// Only the config in force names hosts: a refused reload changes no
    /// name, and a host a reload removes shows its key again.
    #[test]
    fn a_hosts_name_follows_the_config_in_force() {
        let dir = TempDir::new("reload", "host-names");
        let host = |name: &str| {
            format!("\n[hosts.reload-host]\nlanes = 1\nbuilds = 1\ndisplay_name = \"{name}\"\n")
        };
        let path = write(&dir, |text| text + &host("first"));
        let live = live(&path);
        let server = server(&live);
        let shown = || crate::config::shown_host("reload-host");
        assert_eq!(shown(), "first");
        write(&dir, |text| {
            text.replacen("database = \"yard.db\"", "database = \"other.db\"", 1) + &host("refused")
        });
        match reload(&server) {
            Response::Error(error) => assert!(error.to_string().contains("database"), "{error}"),
            Response::Ok(output) => panic!("{}", output.text),
        }
        assert_eq!(shown(), "first");
        write(&dir, |text| text);
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        assert_eq!(shown(), "reload-host");
    }

    /// A role's account changes only while none of its sessions or plain
    /// helpers runs; a `--slot` helper does not count (roles.md section 7).
    #[test]
    fn a_reload_that_moves_a_role_with_work_running_to_another_account_is_refused() {
        use crate::ports::job_runner::{JobState, Usage};
        use crate::store::{Ended, Exit};

        let dir = TempDir::new("reload", "account");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let with_account = |text: String| {
            text.replacen(
                "\n[roles.surveyor]\n",
                "\n[roles.surveyor]\naccount = \"yard-surveyor\"\n",
                1,
            )
        };
        let clock = Arc::new(crate::ports::clock::SystemClock);
        let store = Store::open_configured(&live.get(), clock).unwrap();
        let (store, session) = crate::store::testing::as_running_activation(store, "surveyor");
        let (kept, _) = store.new_kept_helper("model-a", 3).unwrap();
        let placed = store.new_helper("model-a").unwrap();
        store
            .place_helper(placed.id, "example/widgets", "box")
            .unwrap();
        write(&dir, with_account);
        let refused = || match reload(&server) {
            Response::Error(error) => error.to_string(),
            Response::Ok(output) => panic!("{}", output.text),
        };
        let kept_named = format!("helper job {} of surveyor", kept.id.0);
        let error = refused();
        assert!(
            error.contains(&format!("activation A-{session} of surveyor")),
            "{error}"
        );
        assert!(error.contains(&kept_named), "{error}");
        assert_eq!(live.get().role("surveyor").account, None);

        // The kept helper outlives its activation, and is enough.
        store
            .end_activation(session, Exit::Job { succeeded: true }, &Ended::default())
            .unwrap();
        let error = refused();
        assert!(!error.contains("activation A-"), "{error}");
        assert!(error.contains(&kept_named), "{error}");
        assert!(
            !error.contains(&format!("helper job {} ", placed.id.0)),
            "{error}"
        );

        // Only the `--slot` helper still runs.
        store
            .finish_helper(
                kept.id,
                JobState::Succeeded,
                "",
                (None, &Usage::default()),
                None,
            )
            .unwrap();
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        assert_eq!(
            live.get().role("surveyor").account.as_deref(),
            Some("yard-surveyor")
        );
    }

    /// F-9875: a role's account on another machine is held still by the work
    /// placed on that machine, and by nothing else.
    #[test]
    fn a_reload_that_changes_a_remote_account_waits_for_the_work_on_that_machine() {
        use crate::ports::job_runner::{JobState, Usage};
        use crate::store::{Ended, Exit};

        let dir = TempDir::new("reload", "remote-account");
        let mapping = |host: &str, account: &str, uid: u32, runner: &str, digest: &str| {
            format!(
                "\n[roles.surveyor.machines.{host}]\naccount = \"{account}\"\nuid = {uid}\n\
                 runner = \"{runner}\"\npolicy_digest = \"{}\"\n",
                digest.repeat(64)
            )
        };
        let file = |mappings: &str| {
            write(&dir, |text| {
                format!(
                    "{text}\n[hosts.remote]\nlanes = 0\nbuilds = 0\n\
                     \n[hosts.spare]\nlanes = 0\nbuilds = 0\n{mappings}"
                )
            })
        };
        let remote = mapping("remote", "yard-surveyor", 12001, "/run/a.sock", "a");
        let spare = mapping("spare", "yard-surveyor", 12001, "/run/a.sock", "a");
        let path = file(&format!("{remote}{spare}"));
        let live = live(&path);
        let server = server(&live);
        let clock = Arc::new(crate::ports::clock::SystemClock);
        let store = Store::open_configured(&live.get(), clock).unwrap();
        let mut routing = live.get().park_routing();
        routing
            .remote_hosts
            .insert(("surveyor".into(), "remote".into()), Ok(()));
        let store = store.with_routing(routing);
        store
            .set_role_host(&Actor::Admin, "surveyor", "remote")
            .unwrap();
        let (store, session) = crate::store::testing::as_running_activation(store, "surveyor");
        let (kept, _) = store.new_kept_helper("model-a", 3).unwrap();
        let session_named = format!("activation A-{session} of surveyor");
        let kept_named = format!("helper job {} of surveyor", kept.id.0);
        let refused = || match reload(&server) {
            Response::Error(error) => error.to_string(),
            Response::Ok(output) => panic!("{}", output.text),
        };
        let applied = || match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        };

        for changed in [
            mapping("remote", "yard-other", 12001, "/run/a.sock", "a"),
            mapping("remote", "yard-surveyor", 12002, "/run/a.sock", "a"),
            mapping("remote", "yard-surveyor", 12001, "/run/b.sock", "a"),
            String::new(),
        ] {
            file(&format!("{changed}{spare}"));
            let error = refused();
            assert!(error.contains(&session_named), "{error}");
            assert!(error.contains(&kept_named), "{error}");
            assert_eq!(live.get().role("surveyor").machines["remote"].uid, 12001);
        }

        // A new policy bundle there, and an account where nothing runs.
        let moved_spare = mapping("spare", "yard-surveyor", 12009, "/run/a.sock", "a");
        let new_policy = mapping("remote", "yard-surveyor", 12001, "/run/a.sock", "b");
        file(&format!("{new_policy}{moved_spare}"));
        applied();
        let machines = live.get().role("surveyor").machines;
        assert_eq!(machines["remote"].policy_digest, "b".repeat(64));
        assert_eq!(machines["spare"].uid, 12009);

        // The kept helper outlives its activation, and is enough.
        store
            .end_activation(session, Exit::Job { succeeded: true }, &Ended::default())
            .unwrap();
        file(&mapping(
            "remote",
            "yard-surveyor",
            12002,
            "/run/a.sock",
            "b",
        ));
        let error = refused();
        assert!(!error.contains(&session_named), "{error}");
        assert!(error.contains(&kept_named), "{error}");
        let ended = (None, &Usage::default());
        store
            .finish_helper(kept.id, JobState::Succeeded, "", ended, None)
            .unwrap();
        applied();
        assert_eq!(live.get().role("surveyor").machines["remote"].uid, 12002);
    }

    /// A reload waits for a start admitted before it, and then sees the work
    /// that start recorded; a start read from the replaced config is not
    /// admitted (roles.md section 7).
    #[test]
    fn a_reload_during_a_pending_start_waits_for_it_and_then_refuses() {
        let dir = TempDir::new("reload", "pending-start");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let clock = Arc::new(crate::ports::clock::SystemClock);
        let store = Store::open_configured(&live.get(), clock).unwrap();
        let old = live.get();
        let pending = server.shared.admit_accounts(&old, &live).unwrap();
        write(&dir, |text| {
            text.replacen(
                "\n[roles.surveyor]\n",
                "\n[roles.surveyor]\naccount = \"yard-surveyor\"\n",
                1,
            )
        });
        let (told, first) = std::sync::mpsc::channel();
        server.shared.tell_when_accounts_wait(told.clone());
        std::thread::scope(|scope| {
            let reloading = scope.spawn(|| {
                let response = reload(&server);
                let _ = told.send("ended");
                response
            });
            assert_eq!(first.recv().unwrap(), "waiting", "the reload did not wait");
            crate::store::testing::as_running_activation(store, "surveyor");
            drop(pending);
            match reloading.join().unwrap() {
                Response::Error(error) => {
                    assert!(error.to_string().contains("of surveyor"), "{error}")
                }
                Response::Ok(output) => panic!("{}", output.text),
            }
        });
        assert_eq!(live.get().role("surveyor").account, None);
    }

    /// The other order: a start holding the config from before an account
    /// change is turned away.
    #[test]
    fn a_start_read_before_an_account_change_is_not_admitted() {
        let dir = TempDir::new("reload", "stale-start");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let old = live.get();
        write(&dir, |text| {
            text.replacen(
                "\n[roles.surveyor]\n",
                "\n[roles.surveyor]\naccount = \"yard-surveyor\"\n",
                1,
            )
        });
        assert!(server.shared.admit_accounts(&old, &live).is_some());
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        assert!(server.shared.admit_accounts(&old, &live).is_none());
        assert!(server.shared.admit_accounts(&live.get(), &live).is_some());
    }

    /// Order O10: `red_main_holds_merges` changes on a reload, no restart.
    #[test]
    fn a_reload_turns_a_red_mains_merge_hold_off() {
        let dir = TempDir::new("reload", "red-main-holds");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        assert!(live.get().repos["example/widgets"].red_main_holds_merges);
        write(&dir, |text| {
            text.replacen(
                "main_checks = [\"ci\"]\n",
                "main_checks = [\"ci\"]\nred_main_holds_merges = false\n",
                1,
            )
        });
        match reload(&server) {
            Response::Ok(output) => assert_eq!(
                output.value,
                json!({"changed": ["repos.\"example/widgets\".red_main_holds_merges"], "ignored": []})
            ),
            Response::Error(error) => panic!("{error}"),
        }
        assert!(!live.get().repos["example/widgets"].red_main_holds_merges);
    }

    #[test]
    fn a_reload_takes_yards_own_repo_with_no_restart() {
        let dir = TempDir::new("reload", "own-repo");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        write(&dir, |text| {
            text.replacen(
                "\n[service]\n",
                "\n[service]\nown_repo = \"example/widgets\"\n",
                1,
            )
        });
        match reload(&server) {
            Response::Ok(output) => {
                assert_eq!(
                    output.value,
                    json!({"changed": ["service.own_repo"], "ignored": []})
                )
            }
            Response::Error(error) => panic!("{error}"),
        }
        let own = live.get().service.own_repo.clone();
        assert_eq!(own.as_deref(), Some("example/widgets"));
    }

    /// `rerun_failed_checks` changes on a reload, no restart, and the next
    /// pass's conductor config carries it.
    #[test]
    fn a_reload_turns_failed_check_reruns_off_for_the_next_pass() {
        let dir = TempDir::new("reload", "rerun-failed-checks");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let pass = |live: &Live| {
            crate::conductor::settings::Settings::new(live.get(), "example/widgets")
                .rerun_failed_checks()
        };
        assert!(pass(&live));
        write(&dir, |text| {
            text.replacen(
                "main_checks = [\"ci\"]\n",
                "main_checks = [\"ci\"]\nrerun_failed_checks = false\n",
                1,
            )
        });
        match reload(&server) {
            Response::Ok(output) => assert_eq!(
                output.value,
                json!({"changed": ["repos.\"example/widgets\".rerun_failed_checks"], "ignored": []})
            ),
            Response::Error(error) => panic!("{error}"),
        }
        assert!(!pass(&live));
    }

    #[test]
    fn a_file_that_fails_to_load_changes_nothing_and_says_why() {
        let dir = TempDir::new("reload", "fails");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        write(&dir, |text| {
            text.replacen(
                "alert_after_minutes = 30",
                "alert_after_minutes = 7\nalert_after_hours = 1",
                1,
            )
        });
        match reload(&server) {
            Response::Error(error) => {
                assert!(error.contains("config reload: "), "{error}");
                assert!(error.contains("alert_after_hours"), "{error}");
            }
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
        assert!(Arc::ptr_eq(&before, &live.get()));
        assert!(reloads(&live).is_empty());
        // A file that loads but fails a start's checks is the file's too.
        write(&dir, |text| {
            text.replacen("alert_after_minutes = 30", "alert_after_minutes = 7", 1)
                .replacen(
                    &format!("{:?}", Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs")),
                    "\"no-briefs\"",
                    1,
                )
        });
        match reload(&server) {
            Response::Error(error) => assert!(error.contains("[jobs] briefs"), "{error}"),
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
        assert!(Arc::ptr_eq(&before, &live.get()));
    }

    #[test]
    fn a_file_that_changes_a_key_fixed_at_start_is_refused_naming_it() {
        let dir = TempDir::new("reload", "fixed");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        write(&dir, |text| {
            text.replacen("alert_after_minutes = 30", "alert_after_minutes = 7", 1)
                .replacen("socket = \"yardd.sock\"", "socket = \"other.sock\"", 1)
        });
        match reload(&server) {
            Response::Error(error) => {
                assert!(error.contains("changes service.socket,"), "{error}");
                assert!(error.contains("restart yardd"), "{error}");
            }
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
        assert!(Arc::ptr_eq(&before, &live.get()));
        assert!(reloads(&live).is_empty());
        write(&dir, |text| {
            text.replacen("database = \"yard.db\"", "database = \"other.db\"", 1)
        });
        match reload(&server) {
            Response::Error(error) => assert!(error.contains("changes database,"), "{error}"),
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
    }

    /// setup.md section 8: adding or removing the whole `[github]` table
    /// takes a restart, and says so before it looks for a key.
    #[test]
    fn a_reload_that_adds_or_removes_github_is_refused_before_any_key_is_read() {
        use crate::config::testing::unconnected;
        let dir = TempDir::new("reload", "github");
        let path = write(&dir, |text| unconnected(&text));
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        // A key with no file: reading it would be another error.
        let keyed = |text: String| {
            text.replacen(
                "key_path = \"keys/agents.pem\"",
                "key_credential = \"agents.pem\"",
                1,
            )
        };
        let no_repo = |text: String| {
            let start = text.find("[repos.").unwrap();
            let end = text.find("[hosts.").unwrap();
            keyed(format!("{}[repos]\n{}", &text[..start], &text[end..]))
        };
        let refused = |server: &Server, say: &str| match reload(server) {
            Response::Error(error) => {
                assert!(error.contains(say), "{error}");
                error
            }
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        };
        for edit in [&no_repo as &dyn Fn(String) -> String, &keyed] {
            write(&dir, edit);
            let error = refused(&server, "changes github,");
            assert!(error.contains("restart yardd"), "{error}");
            assert!(Arc::ptr_eq(&before, &live.get()));
        }
        // A repo with no `[github]` is the config's own error.
        write(&dir, |text| {
            let start = text.find("[github]").unwrap();
            let end = text.find("[jobs]").unwrap();
            format!("{}{}", &text[..start], &text[end..])
        });
        refused(&server, "[github] is missing");
        assert!(reloads(&live).is_empty());

        // And the other way: the table gone from a yardd that has one.
        write(&dir, |text| {
            let start = text.find("[repos.").unwrap();
            let end = text.find("[hosts.").unwrap();
            format!("{}[repos]\n{}", &text[..start], &text[end..])
        });
        let connected = self::live(&path);
        let server = self::server(&connected);
        write(&dir, |text| unconnected(&text));
        refused(&server, "changes github,");
    }

    /// setup.md section 8: a configured key that is missing or malformed
    /// refuses a reload as it refuses a start. A child process carries
    /// `$CREDENTIALS_DIRECTORY`, so no other test sees it.
    #[test]
    fn a_reload_with_a_key_credential_that_is_no_key_is_refused_and_changes_nothing() {
        const NAME: &str =
            "a_reload_with_a_key_credential_that_is_no_key_is_refused_and_changes_nothing";
        const MARK: &str = "reload-credentials";
        // hermetic: this test sets it for the child it starts below.
        let set = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
        let Some(credentials) = set.filter(|dir| dir.join(MARK).exists()) else {
            let credentials = TempDir::new("reload", "credentials");
            std::fs::write(credentials.join(MARK), "").unwrap();
            let (_, module) = module_path!().split_once("::").unwrap();
            let out = crate::testing::command(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{module}::{NAME}"), "--nocapture"])
                .env("CREDENTIALS_DIRECTORY", &*credentials)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{said}");
            assert!(said.contains("1 passed"), "{said}");
            return;
        };
        let dir = TempDir::new("reload", "credential");
        let keyed = |text: String| {
            text.replacen(
                "key_path = \"keys/agents.pem\"",
                "key_credential = \"agents.pem\"",
                1,
            )
        };
        let path = write(&dir, keyed);
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        assert!(before.github.is_some());
        write(&dir, |text| {
            keyed(text).replacen("alert_after_minutes = 30", "alert_after_minutes = 7", 1)
        });
        let key = credentials.join("agents.pem");
        for (held, why) in [
            ("garbage", "not a PEM file"),
            ("not-connected\n", "the key file is missing"),
        ] {
            std::fs::write(&key, held).unwrap();
            match reload(&server) {
                Response::Error(error) => {
                    assert!(error.contains("[github.agents]"), "{error}");
                    assert!(error.contains(why), "{error}");
                }
                Response::Ok(output) => panic!("reloaded: {}", output.text),
            }
            assert!(Arc::ptr_eq(&before, &live.get()));
        }
        assert!(reloads(&live).is_empty());
        // With the key there, the same file is taken.
        let pem = crate::ports::github::live::tests::key_file("reload-credential");
        std::fs::copy(&*pem, &key).unwrap();
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        assert_eq!(live.get().waits.alert_after_minutes, 7);
    }

    #[test]
    fn a_time_zone_the_system_lacks_is_refused_and_a_changed_one_needs_a_restart() {
        let dir = TempDir::new("reload", "zone");
        let console = |zone: &str| {
            format!("\n[console]\nlisten = \"127.0.0.1:7878\"\ntime_zone = \"{zone}\"\n")
        };
        let path = write(&dir, |text| text + &console("UTC"));
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        write(&dir, |text| text + &console("Nowhere/Land"));
        match reload(&server) {
            Response::Error(error) => {
                assert!(error.contains("changes console.time_zone"), "{error}");
                assert!(error.contains("restart yardd"), "{error}");
            }
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
        write(&dir, |text| text + &console("Europe/Berlin"));
        match reload(&server) {
            Response::Error(error) => {
                assert!(error.contains("changes console.time_zone"), "{error}");
                assert!(error.contains("restart yardd"), "{error}");
            }
            Response::Ok(output) => panic!("reloaded: {}", output.text),
        }
        assert!(Arc::ptr_eq(&before, &live.get()));
        assert!(reloads(&live).is_empty());
    }

    #[test]
    fn a_reload_that_adds_or_drops_tools_turns_worker_pinning_on_or_off() {
        let dir = TempDir::new("reload", "pinning");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        assert!(!server.shared.workers.pinning());
        write(&dir, |text| {
            text + "\n[tools]\nrepo = \"example/widgets\"\n"
        });
        match reload(&server) {
            Response::Ok(output) => assert!(output.text.contains("tools.repo"), "{}", output.text),
            Response::Error(error) => panic!("{error}"),
        }
        assert!(server.shared.workers.pinning());
        write(&dir, |text| text);
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        assert!(!server.shared.workers.pinning());
    }

    #[test]
    fn only_admin_reloads_whatever_enforce_says() {
        let dir = TempDir::new("reload", "admin");
        let live = live(&write(&dir, |text| text));
        let config = live.get();
        let store =
            Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
        let command = command();
        assert!(authz::always_applied(&command));
        assert!(authz::authorize(&Actor::Admin, &command, &store, &config).is_ok());
        for actor in [
            Actor::Owner,
            Actor::Identity("role:surveyor".to_string()),
            Actor::Identity("lane:t-1".to_string()),
            Actor::Identity("worker:lane-host".to_string()),
        ] {
            let refused = authz::authorize(&actor, &command, &store, &config).unwrap_err();
            assert!(refused.0.contains("only admin"), "{actor:?}: {}", refused.0);
        }
    }

    /// Main red with one failed check: a held ticket waits on it.
    pub(super) struct RedMain;

    impl super::super::Lanes for RedMain {
        fn pass(
            &self,
            _: crate::types::TicketId,
            _: &Shared,
        ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
            unreachable!("no ticket to launch")
        }
        fn main_ci(
            &self,
            _: &str,
        ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
            Ok(crate::ports::github::BaseCi::Red)
        }
        fn main_failed(
            &self,
            _: &str,
        ) -> Result<Vec<crate::ports::github::Check>, crate::conductor::ConductorError> {
            Ok(vec![crate::ports::github::Check {
                name: "test".to_string(),
                state: crate::ports::github::CheckState::Failed,
                run: Some(crate::ports::github::RunAttempt { run: 7, attempt: 1 }),
                queued: false,
                platform: None,
                conclusion: crate::ports::github::CheckState::Failed.conclusion(),
            }])
        }
        fn adopt(
            &self,
            _: crate::types::TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
            unreachable!("no adoption")
        }
    }

    /// settings.md ticket 3: no component holds a copy of the config taken
    /// at start. The dispatcher and the lanes were made before the reload;
    /// the next alert waits the new `alert_after_minutes`, and the next
    /// pass's check is the new `check`.
    #[test]
    fn a_reload_is_seen_by_the_next_alert_and_the_next_check() {
        use crate::ports::job_runner::JobRunner;
        use crate::store::{PostFilter, PostKind};
        use crate::types::Timestamp;

        let dir = TempDir::new("reload", "next-use");
        // No repo names its checks: the failed one makes main red.
        let base = |text: String| {
            text.replace("required_checks = [\"ci\"]\n", "")
                .replace("main_checks = [\"ci\"]\n", "")
        };
        let path = write(&dir, base);
        let live = live(&path);
        let repo = "example/widgets";
        let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let clock: Arc<dyn crate::ports::clock::Clock> = fake.clone();
        let store = Store::open(&live.get().database, clock.clone()).unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.to_string();
        let id = store.new_ticket(&new).unwrap().id;
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher =
            crate::dispatcher::Dispatcher::new(&live, clock, Arc::new(RedMain), shared.clone())
                .unwrap();
        let lanes = super::super::LiveLanes {
            config: live.clone(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(super::super::Workers::default()),
            tokens: Default::default(),
            lane_tokens: Default::default(),
        };
        // One pass's runner, made before the reload and used after it: its
        // next check starts on the config in force then.
        let host = live.get().service.host.clone();
        let build = |config: &Config| -> Result<
            Box<dyn crate::ports::job_runner::JobRunner>,
            crate::conductor::ConductorError,
        > { Ok(Box::new(lanes.pass_ports(config, repo, &host)?.jobs)) };
        let pass = super::super::FreshJobs::new(&live, &build, live.get()).unwrap();
        let check = || pass.check_command().unwrap()[0].clone();
        assert_eq!(check(), "cargo test");
        // The ticket waits on red main, which opens `main:<repo>`.
        shared.lock().paused = true;
        dispatcher.tick().unwrap();
        store.condition_hold(&format!("main:{repo}"), id).unwrap();
        dispatcher.tick().unwrap();
        assert_eq!(store.open_conditions().unwrap().len(), 1);
        let alerts = || {
            store
                .read_posts(&PostFilter {
                    addressee: "flywheel",
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                })
                .unwrap()
                .len()
        };
        // Six minutes on: under the file's 30, no alert.
        fake.advance(Duration::from_secs(6 * 60));
        dispatcher.tick().unwrap();
        assert_eq!(alerts(), 0);

        write(&dir, |text| {
            base(text)
                .replacen("alert_after_minutes = 30", "alert_after_minutes = 5", 1)
                .replacen("check = \"cargo test\"", "check = \"make verify\"", 1)
        });
        super::reload(&live, &store, &shared, "admin").unwrap();
        dispatcher.tick().unwrap();
        dispatcher.tick().unwrap();
        assert_eq!(alerts(), 1);
        assert_eq!(check(), "make verify");
    }

    /// A pass's runner as [`super::super::LiveLanes`] makes it, a live
    /// runner from the config in force, whose jobs a fake shared across
    /// rebuilds runs: each check it starts records the command of the order
    /// the live runner writes for it, the command the check would run.
    struct OrdersChecks {
        live: crate::ports::job_runner::live::LiveJobRunner,
        fake: std::rc::Rc<crate::ports::job_runner::fake::FakeJobRunner>,
        checks: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    }

    impl crate::ports::job_runner::JobRunner for OrdersChecks {
        fn pick(
            &self,
            spec: &crate::ports::job_runner::JobSpec,
        ) -> Option<crate::ports::job_runner::Pick> {
            self.fake.pick(spec)
        }
        fn start(
            &self,
            key: &str,
            spec: &crate::ports::job_runner::JobSpec,
        ) -> Result<crate::ports::job_runner::JobHandle, crate::ports::PortError> {
            if spec.kind == crate::ports::job_runner::JobKind::Check {
                let order = self.live.prepare(spec)?;
                self.checks.borrow_mut().push(order.check.unwrap().check);
            }
            self.fake.start(key, spec)
        }
        fn find(
            &self,
            key: &str,
        ) -> Result<Option<crate::ports::job_runner::JobHandle>, crate::ports::PortError> {
            self.fake.find(key)
        }
        fn stop(&self, key: &str) -> Result<(), crate::ports::PortError> {
            self.fake.stop(key)
        }
        fn wait(
            &self,
            job: &crate::ports::job_runner::JobHandle,
        ) -> Result<crate::ports::job_runner::JobState, crate::ports::PortError> {
            self.fake.wait(job)
        }
        fn result(
            &self,
            job: &crate::ports::job_runner::JobHandle,
        ) -> Result<crate::ports::job_runner::JobResult, crate::ports::PortError> {
            self.fake.result(job)
        }
        fn check_command(&self) -> Option<Vec<String>> {
            crate::ports::job_runner::JobRunner::check_command(&self.live)
        }
        fn reads_result(&self, kind: crate::ports::job_runner::JobKind) -> bool {
            self.fake.reads_result(kind)
        }
        fn ends_through_tool(&self, kind: crate::ports::job_runner::JobKind) -> bool {
            self.fake.ends_through_tool(kind)
        }
    }

    /// t-597: a pass begun on the old file, run after a reload that changes
    /// the repo's `check`, starts its check on the new command: the check
    /// job the conductor starts is ordered with it, not merely the runner's
    /// `check_command`.
    #[test]
    fn a_pass_run_after_a_reload_starts_its_check_on_the_new_command() {
        use crate::ports::job_runner::JobKind;

        let dir = TempDir::new("reload", "pass-check");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let repo = "example/widgets";
        let started = live.get();
        let host = started.service.host.clone();
        let store = Store::open(
            &started.database,
            Arc::new(crate::ports::clock::SystemClock),
        )
        .unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.to_string();
        let id = store.new_ticket(&new).unwrap().id;
        let shared = Shared::new(1);
        let lanes = super::super::LiveLanes {
            config: live.clone(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(super::super::Workers::default()),
            tokens: Default::default(),
            lane_tokens: Default::default(),
        };
        let fake = std::rc::Rc::new(crate::ports::job_runner::fake::FakeJobRunner::new());
        let checks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        // The pass begins on the file in force before the reload.
        write(&dir, |text| {
            text.replacen("check = \"cargo test\"", "check = \"make verify\"", 1)
        });
        super::reload(&live, &store, &shared, "admin").unwrap();
        let github = crate::ports::github::fake::FakeCodeHost::new();
        let git = crate::ports::git::fake::FakeGit::new();
        // The production pass wiring, over fake git and GitHub; only what a
        // local start runs is wrapped, to record the check's order.
        let report = lanes.pass_on(
            &store,
            &started,
            &started,
            id,
            &shared,
            repo,
            &host,
            &github,
            &git,
            &|live| {
                Box::new(OrdersChecks {
                    live,
                    fake: fake.clone(),
                    checks: checks.clone(),
                })
            },
        );
        let kinds: Vec<JobKind> = fake.started().iter().map(|spec| spec.kind).collect();
        assert!(kinds.contains(&JobKind::Check), "{kinds:?} {report:?}");
        assert_eq!(*checks.borrow(), ["make verify"], "{report:?}");
    }

    /// The production pass wiring raises the dispatcher's wake when a job
    /// of the pass ends, inside the pass: run over fake git and GitHub, a
    /// pass that starts and waits on a job leaves the wake raised, though
    /// nothing else (no reload, no pass end) raised it.
    #[test]
    fn a_job_that_ends_inside_a_live_pass_raises_the_wake() {
        let dir = TempDir::new("reload", "pass-wake");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let repo = "example/widgets";
        let started = live.get();
        let host = started.service.host.clone();
        let store = Store::open(
            &started.database,
            Arc::new(crate::ports::clock::SystemClock),
        )
        .unwrap();
        let mut new = crate::store::testing::new_ticket("t", &[]);
        new.repo = repo.to_string();
        let id = store.new_ticket(&new).unwrap().id;
        let shared = Shared::new(1);
        let lanes = super::super::LiveLanes {
            config: live.clone(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(super::super::Workers::default()),
            tokens: Default::default(),
            lane_tokens: Default::default(),
        };
        let fake = std::rc::Rc::new(crate::ports::job_runner::fake::FakeJobRunner::new());
        let checks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let github = crate::ports::github::fake::FakeCodeHost::new();
        let git = crate::ports::git::fake::FakeGit::new();
        assert!(!shared.wake.raised());
        let report = lanes.pass_on(
            &store,
            &started,
            &started,
            id,
            &shared,
            repo,
            &host,
            &github,
            &git,
            &|live| {
                Box::new(OrdersChecks {
                    live,
                    fake: fake.clone(),
                    checks: checks.clone(),
                })
            },
        );
        assert!(!fake.started().is_empty(), "no job started: {report:?}");
        assert!(shared.wake.raised(), "{report:?}");
    }

    pub(super) fn spec(
        kind: crate::ports::job_runner::JobKind,
        ticket: crate::types::TicketId,
    ) -> crate::ports::job_runner::JobSpec {
        crate::ports::job_runner::JobSpec {
            edit: false,
            models: None,
            lane: Default::default(),
            token_limit: None,
            command: None,
            slot: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket,
            ticket_kind: crate::store::TicketKind::Task,
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: crate::types::Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        }
    }

    /// A runner whose check is the `check` of `repo` in the config it was
    /// built from, and a record of each build.
    fn built_from<'a>(
        builds: &'a std::cell::RefCell<Vec<String>>,
        repo: &'a str,
    ) -> impl Fn(
        &Config,
    ) -> Result<
        Box<dyn crate::ports::job_runner::JobRunner>,
        crate::conductor::ConductorError,
    > + 'a {
        move |config: &Config| {
            let check = config.repos[repo].check.clone();
            builds.borrow_mut().push(check.clone());
            let runner = crate::ports::job_runner::fake::FakeJobRunner::new();
            runner.use_check_command(Some(&[check.as_str()]));
            Ok(Box::new(runner))
        }
    }

    /// settings.md ticket 3: a job started after a reload starts on the new
    /// file's settings, the runner a job started on goes on serving it, and
    /// settings the new file cannot give are an error, not the old ones.
    #[test]
    fn a_job_started_after_a_reload_runs_on_the_new_file_and_never_the_old_one() {
        use crate::ports::job_runner::{JobKind, JobRunner};

        let dir = TempDir::new("reload", "start");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let repo = "example/widgets";
        let (store, _clock) = crate::store::testing::store();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "lane-host").unwrap();
        let builds = std::cell::RefCell::new(Vec::new());
        let build = built_from(&builds, repo);
        let pass = super::super::FreshJobs::new(&live, &build, live.get()).unwrap();
        let before = store.new_job(run, id, JobKind::Fix).unwrap();
        pass.start(&before.key, &spec(JobKind::Fix, id)).unwrap();
        assert_eq!(builds.borrow().last().unwrap(), "cargo test");

        let shared = Shared::new(1);
        write(&dir, |text| {
            text.replacen("check = \"cargo test\"", "check = \"make verify\"", 1)
        });
        super::reload(&live, &store, &shared, "admin").unwrap();
        let after = store.new_job(run, id, JobKind::Fix).unwrap();
        pass.start(&after.key, &spec(JobKind::Fix, id)).unwrap();
        // Each start builds its runner again, so it is seen at once.
        assert_eq!(builds.borrow().last().unwrap(), "make verify");
        assert_eq!(pass.check_command().unwrap()[0], "make verify");
        // The job started before the reload is still found where it runs.
        assert!(pass.find(&before.key).is_ok());

        // A new file the pass's runner cannot be made from is no leave to
        // start on the old one.
        let refusing =
            |config: &Config| -> Result<Box<dyn JobRunner>, crate::conductor::ConductorError> {
                match config.repos[repo].check == "make verify" {
                    true => Ok(Box::new(
                        crate::ports::job_runner::fake::FakeJobRunner::new(),
                    )),
                    false => Err(crate::conductor::ConductorError::Missing("the repo")),
                }
            };
        let pass = super::super::FreshJobs::new(&live, &refusing, live.get()).unwrap();
        write(&dir, |text| {
            text.replacen("check = \"cargo test\"", "check = \"make other\"", 1)
        });
        super::reload(&live, &store, &shared, "admin").unwrap();
        let last = store.new_job(run, id, JobKind::Fix).unwrap();
        let error = pass.start(&last.key, &spec(JobKind::Fix, id)).unwrap_err();
        assert!(
            error.to_string().contains("cannot run this pass's jobs"),
            "{error}"
        );
        assert_eq!(pass.check_command(), None);
    }

    /// A review launched after a reload, with trust on, is on the review
    /// runner the new file gives.
    #[test]
    fn a_review_launched_after_a_reload_is_on_the_new_files_review_runner() {
        use crate::ports::job_runner::remote::ReviewRouter;
        use crate::ports::job_runner::{JobKind, JobRunner};

        let dir = TempDir::new("reload", "review");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let repo = "example/widgets";
        let (store, _clock) = crate::store::testing::store();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "lane-host").unwrap();
        store.trust_reviews("admin").unwrap();
        let lanes = crate::ports::job_runner::fake::FakeJobRunner::new();
        let builds = std::cell::RefCell::new(Vec::new());
        let build = built_from(&builds, repo);
        let review = super::super::FreshJobs::new(&live, &build, live.get()).unwrap();
        let router = ReviewRouter {
            lanes: &lanes,
            review,
            store: &store,
        };
        let first = store.new_job(run, id, JobKind::Review).unwrap();
        router
            .start(&first.key, &spec(JobKind::Review, id))
            .unwrap();
        assert_eq!(builds.borrow().last().unwrap(), "cargo test");

        write(&dir, |text| {
            text.replacen("check = \"cargo test\"", "check = \"make verify\"", 1)
        });
        // The trusting store is the router's; yardd's own host runs in
        // process, which trust refuses, so the reload reads another.
        let (other, _) = crate::store::testing::store();
        super::reload(&live, &other, &Shared::new(1), "admin").unwrap();
        let second = store.new_job(run, id, JobKind::Review).unwrap();
        router
            .start(&second.key, &spec(JobKind::Review, id))
            .unwrap();
        assert_eq!(builds.borrow().last().unwrap(), "make verify");
        assert!(lanes.started().is_empty());
    }

    /// A build admission of a running pass reads the host's ceiling as the
    /// file holds it now.
    #[test]
    fn a_pass_admits_under_the_ceiling_a_reload_lowered() {
        let dir = TempDir::new("reload", "caps");
        let path = write(&dir, |text| {
            text.replacen("\nbuilds = 1\n", "\nbuilds = 3\n", 1)
        });
        let live = live(&path);
        let started = live.get();
        let host = started.service.host.clone();
        let (store, _clock) = crate::store::testing::store();
        let shared = Shared::new(1);
        super::super::admit_caps(&store, Some(&live), &started, &shared, &host).unwrap();
        assert_eq!(shared.slots(&host).cap(), 3);
        write(&dir, |text| text);
        super::reload(&live, &store, &shared, "admin").unwrap();
        // Applied by the dispatcher, then by the pass's next admission.
        crate::dispatcher::apply_caps(&store, &live.get(), &shared, &host).unwrap();
        assert_eq!(shared.slots(&host).cap(), 1);
        super::super::admit_caps(&store, Some(&live), &started, &shared, &host).unwrap();
        assert_eq!(shared.slots(&host).cap(), 1);
    }

    #[test]
    fn a_reload_that_breaks_the_passkey_relying_party_is_refused_and_changes_nothing() {
        let dir = TempDir::new("reload", "relying");
        let console = |extra: &str| format!("\n[console]\nlisten = \"127.0.0.1:7878\"\n{extra}");
        let path = write(&dir, |text| text + &console(""));
        let live = live(&path);
        let server = server(&live);
        let before = live.get();
        for extra in [
            "rp_id = \"example.test\"\n",
            "rp_id = \"other.test\"\norigin = \"https://example.test\"\n",
            "rp_id = \"example.test\"\norigin = \"http://example.test\"\n",
        ] {
            write(&dir, |text| text + &console(extra));
            match reload(&server) {
                Response::Error(error) => assert!(error.contains("config reload: "), "{error}"),
                Response::Ok(output) => panic!("reloaded {extra:?}: {}", output.text),
            }
            assert!(Arc::ptr_eq(&before, &live.get()), "{extra:?}");
        }
        assert!(reloads(&live).is_empty());
    }

    #[test]
    fn reload_reports_a_newly_ignored_set_value() {
        let dir = TempDir::new("reload", "ignored-output");
        let pool =
            |text: String| text + "\n[[models.pool]]\nmodel = \"model-a\"\nfamily = \"family-a\"\n";
        let path = write(&dir, pool);
        let live = live(&path);
        let server = server(&live);
        let store = Store::open_configured(&live.get(), Arc::new(crate::ports::clock::SystemClock))
            .unwrap();
        store
            .set_setting(
                "models.fix",
                Some(r#"["model-a-large", "model-a"]"#),
                "admin",
                "t",
                |_| Ok(()),
            )
            .unwrap();
        write(&dir, |text| pool(text).replace("model-a-large", "model-a"));
        match reload(&server) {
            Response::Ok(output) => assert!(
                output.text.contains("model-a-large"),
                "reload output: {}",
                output.text
            ),
            Response::Error(error) => panic!("{error}"),
        }
    }

    #[test]
    fn ignored_values_are_reported_once_per_transition_and_alerted_together() {
        let dir = TempDir::new("reload", "ignored-transitions");
        let chief = |text: String| {
            text.replace(
                "[roles.flywheel]\nactivations = false",
                "[roles.flywheel]\nactivations = false\nchief = true",
            )
        };
        let path = write(&dir, chief);
        let live = live(&path);
        let server = server(&live);
        let store = Store::open_configured(&live.get(), Arc::new(crate::ports::clock::SystemClock))
            .unwrap();
        for key in ["models.fix", "models.build"] {
            store
                .set_setting(key, Some(r#"["model-a-large"]"#), "admin", "t", |_| Ok(()))
                .unwrap();
        }
        write(&dir, |text| {
            chief(text)
                + "\n[roles.surveyor.wake_models]\npost = { model = \"model-a-large\", family = \"family-a\", effort = \"high\" }\n"
        });
        let output = match reload(&server) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{error}"),
        };
        for key in ["models.fix", "models.build"] {
            assert!(output.text.contains(key), "{}", output.text);
        }
        let ignored = output.value["ignored"].as_array().unwrap();
        assert_eq!(ignored.len(), 2);
        for item in ignored {
            let reason = item["reason"].as_str().unwrap();
            assert!(reason.contains("model-a-large"), "{reason}");
            assert!(output.text.contains(reason), "{}", output.text);
        }
        let posts = store.posts_after(0).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, "flywheel");
        let body = format!(
            "{}\n{}",
            posts[0].body,
            posts[0].detail.as_deref().unwrap_or("")
        );
        for key in ["models.fix", "models.build"] {
            assert!(body.contains(key), "{body}");
        }
        assert!(body.contains("model-a-large"), "{body}");
        match reload(&server) {
            Response::Ok(output) => assert_eq!(output.value["ignored"], json!([])),
            Response::Error(error) => panic!("{error}"),
        }
        assert_eq!(store.posts_after(0).unwrap().len(), 1);
        write(&dir, chief);
        assert!(matches!(reload(&server), Response::Ok(_)));
        write(&dir, |text| {
            chief(text)
                + "\n[roles.surveyor.wake_models]\npost = { model = \"model-a-large\", family = \"family-a\", effort = \"high\" }\n"
        });
        match reload(&server) {
            Response::Ok(output) => {
                assert_eq!(output.value["ignored"].as_array().unwrap().len(), 2)
            }
            Response::Error(error) => panic!("{error}"),
        }
        assert_eq!(store.posts_after(0).unwrap().len(), 2);
    }

    #[test]
    fn start_alerts_the_owner_when_there_is_no_chief() {
        let dir = TempDir::new("reload", "start-ignored");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = Store::open_configured(&live.get(), Arc::new(crate::ports::clock::SystemClock))
            .unwrap();
        store
            .set_setting(
                "models.fix",
                Some(r#"["missing-model"]"#),
                "admin",
                "t",
                |_| Ok(()),
            )
            .unwrap();
        crate::settings::at_start(&live.get(), &store).unwrap();
        let posts = store.posts_after(0).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0].addressee, "owner");
        let body = format!(
            "{}\n{}",
            posts[0].body,
            posts[0].detail.as_deref().unwrap_or("")
        );
        assert!(
            body.contains("models.fix") && body.contains("missing-model"),
            "{body}"
        );
        store
            .ignore_setting("models.fix", "an earlier reason")
            .unwrap();
        crate::settings::at_start(&live.get(), &store).unwrap();
        assert_eq!(store.posts_after(0).unwrap().len(), 1);
    }

    /// settings.md ticket 3: a stored model list naming a model the new file
    /// drops is not used, `setting.ignored` says so once, and the reload
    /// applies.
    #[test]
    fn a_reload_that_drops_a_model_a_set_value_names_ignores_that_value_and_applies() {
        let dir = TempDir::new("reload", "ignored");
        let pool =
            |text: String| text + "\n[[models.pool]]\nmodel = \"model-a\"\nfamily = \"family-a\"\n";
        let path = write(&dir, pool);
        let live = live(&path);
        let server = server(&live);
        let store = Store::open_configured(&live.get(), Arc::new(crate::ports::clock::SystemClock))
            .unwrap();
        store
            .set_setting(
                "models.fix",
                Some(r#"["model-a-large", "model-a"]"#),
                "admin",
                "t",
                |_| Ok(()),
            )
            .unwrap();
        store
            .set_setting("models.build", Some(r#"["model-a"]"#), "admin", "t", |_| {
                Ok(())
            })
            .unwrap();
        // The file still holds both names: nothing is ignored.
        match reload(&server) {
            Response::Ok(_) => {}
            Response::Error(error) => panic!("{error}"),
        }
        let ignored_events = || {
            store
                .setting_events()
                .unwrap()
                .into_iter()
                .filter(|event| event.name == "setting.ignored")
                .map(|event| event.payload)
                .collect::<Vec<_>>()
        };
        assert!(ignored_events().is_empty());
        // The new file has no `model-a-large`.
        write(&dir, |text| {
            pool(text).replace("model-a-large", "model-a").replacen(
                "alert_after_minutes = 30",
                "alert_after_minutes = 7",
                1,
            )
        });
        for first in [true, false] {
            match reload(&server) {
                Response::Ok(output) => {
                    let named = output.text.contains("waits.alert_after_minutes");
                    assert_eq!(named, first, "{}", output.text);
                }
                Response::Error(error) => panic!("{error}"),
            }
        }
        assert_eq!(live.get().waits.alert_after_minutes, 7);
        let ignored = ignored_events();
        assert_eq!(ignored.len(), 1, "{ignored:?}");
        assert_eq!(ignored[0]["key"], "models.fix");
        assert!(
            ignored[0]["reason"]
                .as_str()
                .unwrap()
                .contains("model-a-large"),
            "{ignored:?}"
        );
        let stored = store.settings().unwrap();
        assert!(
            stored
                .iter()
                .any(|s| s.key == "models.fix" && s.ignored.is_some())
        );
        assert!(
            stored
                .iter()
                .any(|s| s.key == "models.build" && s.ignored.is_none())
        );
    }

    #[test]
    fn successful_reload_clears_hold_but_a_refused_reload_does_not() {
        use crate::ports::clock::fake::FakeClock;
        use crate::store::testing::activation_failed_to_start as failed;
        use crate::types::Timestamp;
        let dir = crate::testing::TempDir::new("activation-host", "reload");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store =
            Store::open_configured(&live.get(), Arc::new(FakeClock::new(Timestamp(1000)))).unwrap();
        for _ in 0..3 {
            failed(&store);
        }
        std::fs::write(&path, "not valid toml").unwrap();
        assert!(super::reload(&live, &store, &crate::service::Shared::new(1), "admin").is_err());
        assert!(store.activations_held().unwrap());
        write(&dir, |text| text);
        super::reload(&live, &store, &crate::service::Shared::new(1), "admin").unwrap();
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(!store.activations_held().unwrap());
    }
}
