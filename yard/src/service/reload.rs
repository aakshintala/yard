//! `yard config reload` (`docs/design/settings.md`, "`yard config
//! reload`"): `yardd` reads its config file again and puts it in force in
//! one step, with no restart.

use std::sync::Mutex;

use super::Shared;
use crate::config::{Config, Live, live::changed_keys};
use crate::store::Store;

/// The keys that cannot change while `yardd` runs: what it opened or bound
/// at start.
pub const FIXED: [&str; 5] = [
    "database",
    "service.socket",
    "service.worker_listen",
    "console.listen",
    "console.time_zone",
];

/// One reload at a time: two would each compare against the same file.
static RELOADING: Mutex<()> = Mutex::new(());

/// Read the file the config in force was loaded from, check it as a start
/// checks it, and put it in force; `config.reloaded` is appended, naming the
/// keys that changed, as `by`. Returns those keys. Refused, changing
/// nothing, when the file fails to load or to pass a start's checks, and
/// when it changes a key of [`FIXED`].
pub fn reload(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
) -> Result<Vec<String>, String> {
    let _one = RELOADING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let old = live.get();
    let path = old
        .source
        .clone()
        .ok_or("yardd's config was not read from a file, so there is none to read again")?;
    let (new, file) = Config::load_with_file(&path).map_err(|error| error.to_string())?;
    let keys = checked(&new, store)?;
    let fixed = fixed_changed(&old, &new);
    if !fixed.is_empty() {
        return Err(format!(
            "{} changes {}, which cannot change while yardd runs: restart yardd to change it",
            path.display(),
            fixed.join(", ")
        ));
    }
    // debt: settings.md applies the stored `yard set` values here, after the
    // file alone passed, ignoring with `setting.ignored` each one the new
    // file no longer allows. No set value exists until settings.md ticket 1
    // builds `yard set`; upgrade with it.
    let changed = changed_keys(&live.file(), &file);
    store
        .record_config_reloaded(by, &changed)
        .map_err(|error| error.to_string())?;
    // Worker pinning follows `[tools]` in the file now in force.
    shared.workers.set_pinning(new.tools.is_some());
    live.replace(new, file);
    shared.lock().keys = keys;
    Ok(changed)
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
    let keys = super::load_keys(config)?;
    super::workers::check_tokens(config)?;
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
    ]
    .into_iter()
    .zip(FIXED)
    .filter_map(|(differs, key)| differs.then_some(key))
    .collect()
}

/// What `yard config reload` prints.
pub fn reloaded_text(changed: &[String]) -> String {
    match changed.is_empty() {
        true => "config reloaded: no key changed".to_string(),
        false => format!("config reloaded: {} changed", changed.join(", ")),
    }
}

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
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = crate::config::testing::text("yard.db").replacen(
            "\"briefs\"",
            &format!("{briefs:?}"),
            1,
        );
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

    fn server(live: &Live) -> Server {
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
    fn reload(server: &Server) -> Response {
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
    fn a_reload_puts_a_changed_file_in_force_and_names_its_keys_but_no_value() {
        let dir = TempDir::new("reload", "applies");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let server = server(&live);
        // Held by a component across the reload: it sees the new file.
        let held = live.clone();
        match reload(&server) {
            Response::Ok(output) => {
                assert_eq!(output.value, json!({"changed": []}));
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
                assert_eq!(output.value, json!({ "changed": keys }));
                assert!(!output.text.contains("make verify"), "{}", output.text);
            }
            Response::Error(error) => panic!("{error}"),
        }
        let config = held.get();
        assert_eq!(config.waits.alert_after_minutes, 7);
        assert_eq!(config.repos["example/widgets"].check, "make verify");
        let reloads = reloads(&live);
        assert_eq!(
            reloads,
            [
                json!({"by": "admin", "changed": []}),
                json!({"by": "admin", "changed": keys})
            ]
        );
        assert!(!format!("{reloads:?}").contains("make verify"));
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
            Response::Error(error) => assert!(error.contains("Nowhere/Land"), "{error}"),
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
    struct RedMain;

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
}
