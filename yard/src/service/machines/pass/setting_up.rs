//! Setting a machine up from the pass (machines.md section 2): it makes the
//! machine a yes paid for, takes it through the setup steps, and repeats the
//! two steps a sleep can undo. The pass looks at one machine once at a time,
//! so setup and leaving never run together.
//!
//! Edit it for: what setup is given, what its outcomes tell the person, and
//! how it goes on. What a step does is in `machines/setup/`.

use serde_json::Value;

use super::*;
use crate::ports::redact::{Redactor, RedactorConfig};
use crate::service::actor;
use crate::service::machines::setup::{
    self, SetupError,
    join::{Reach, Tool},
    setup_stopped,
    steps::{self, Inputs, Outcome},
};

const SETUP: &str = "setup";
const SIGN_IN: &str = "signin";
const PRICE_BACK: &str = "the price is within your yes again";

type EmailFor = dyn Fn() -> Option<String> + Send + Sync;
type TokenFor = dyn Fn(&Config, &str, &Value) -> Result<String, Failure> + Send + Sync;
type SlotFor = dyn Fn(&Config, &Shared, &str) -> Result<(), String> + Send + Sync;

/// What setup needs of `yardd` beside the config.
pub(crate) struct SettingUp {
    /// All 40 digits of the commit `yardd` was built from.
    pub commit: Option<&'static str>,
    /// The address `yardd`'s own commits carry.
    pub email: Box<EmailFor>,
    /// Mints a short-lived GitHub token for one repo with these permissions.
    pub token: Box<TokenFor>,
    /// Takes a build slot on the host, has its worker answer, and frees it.
    pub slot: Box<SlotFor>,
}

/// [`Inputs`] that outlive the config they were read from.
struct Given {
    email: String,
    commit: &'static str,
    repo: String,
    url: String,
    repos: Vec<String>,
    toolchain: Option<String>,
    tools: Vec<Tool>,
    reach: Reach,
    network: Arc<dyn PrivateNetwork>,
}

/// An address beside `ip`, for the network's own policy test.
fn beside(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V4(ip) => std::net::Ipv4Addr::from(u32::from(ip) ^ 1).into(),
        std::net::IpAddr::V6(ip) => std::net::Ipv6Addr::from(u128::from(ip) ^ 1).into(),
    }
}

/// The model tools the config runs, each with the command that says whether
/// it is signed in.
fn tools(config: &Config) -> Vec<Tool> {
    let tool = |(name, harness): (&String, &crate::config::Harness)| {
        let asks = harness::Driver::named(name).and_then(harness::Driver::login_status_args);
        let asks = asks.map(|args| format!("{} {}", harness.program, args.join(" ")));
        Tool {
            name: name.clone(),
            status: asks,
        }
    };
    config.harness.iter().map(tool).collect()
}

impl Pass<'_> {
    /// All that setup needs, or what is missing. Read before a machine is
    /// made, so none is paid for that can't be set up.
    fn given(&self, setting: &SettingUp, host: &str) -> Result<Given, String> {
        let config = self.config;
        let commit = setting.commit.ok_or(
            "this yardd was not built from a git checkout, so the machine can't build the same one",
        )?;
        let email = (setting.email)()
            .filter(|email| !email.is_empty())
            .ok_or("git on yardd's machine has no user.email")?;
        let repo = config.own_repo().ok_or("the config names no own repo")?;
        let url = config
            .client
            .url
            .clone()
            .ok_or("[client] url is not set; rented hosts need yardd's network API address")?;
        let parsed = url::Url::parse(&url).map_err(|error| format!("[client] url: {error}"))?;
        let api_port = parsed
            .port_or_known_default()
            .ok_or("[client] url names no port")?;
        let listen = config
            .service
            .worker_listen
            .ok_or("[service] worker_listen is not set")?;
        let network = self.network.clone().ok_or("[network] is not set up")?;
        let rented = config.hosts.get(host).and_then(|host| host.rented.as_ref());
        let toolchain = match rented.and_then(|rented| rented.toolchain.as_ref()) {
            Some(path) => Some(
                std::fs::read_to_string(path)
                    .map_err(|error| format!("its toolchain script can't be read: {error}"))?,
            ),
            None => None,
        };
        Ok(Given {
            email,
            commit,
            repo: repo.to_string(),
            url,
            repos: config.repos.keys().cloned().collect(),
            toolchain,
            tools: tools(config),
            reach: Reach {
                yardd: listen.ip(),
                worker_port: listen.port(),
                api_port,
                denied_port: 22,
                other: beside(listen.ip()),
            },
            network,
        })
    }

    fn setup_told(&self, host: &str, why: &str, act: &str) -> Result<(), PassError> {
        Ok(self.tell(
            host,
            SETUP,
            format!("{} can't be set up: {why}", shown_host(host)),
            "It takes no tickets.",
            act,
        )?)
    }

    fn setup_halted(&self, row: &RentedMachine) -> Result<(), PassError> {
        let host = &row.host;
        let act = format!(
            "Fix that, then run `yard host rent {0}` to go on, or `yard host delete {0}`.",
            shown_host(host)
        );
        Ok(self.raise(
            format!("machine {host} {SETUP}"),
            Card {
                first: format!("{}'s setup stopped", shown_host(host)),
                means: "It takes no tickets. See Show the detail for the redacted error lines."
                    .into(),
                act: vec![act],
                detail: Some(row.why.clone()),
                ..Card::default()
            },
        )?)
    }

    /// Make the machine a yes was given for, once.
    pub(super) fn make(&self, row: RentedMachine) -> Result<(), PassError> {
        let Some(setting) = self.setup else {
            return Ok(());
        };
        let host = &row.host;
        if row.wanted != UP {
            return match setup_stopped(&row.why) {
                true => self.setup_halted(&row),
                false => Ok(()),
            };
        }
        if !self.rented_in_config(host) {
            return Ok(());
        }
        let mut watch = self.store.machine_watch(row.id)?;
        if watch.retry_at.is_some_and(|at| self.now < at) {
            return Ok(());
        }
        let Some(rental) = (self.rental)(&row.service) else {
            return self.no_service(row, watch);
        };
        if let Err(why) = self.given(setting, host) {
            return self.setup_told(host, &why, "Set that up: yard tries again by itself.");
        }
        let lease = self.config.service.worker_lease_secs;
        let secs = (self.now / 1000) as u64;
        let made = setup::create(self.store, rental.as_ref(), row.id, secs, lease, None);
        let again = format!("Run `yard host rent {}` for a new yes.", shown_host(host));
        match made {
            Ok(made) => {
                let text = format!("{}'s machine is made.", shown_host(host));
                self.end_told(host, &[SETUP, "service"], &text)?;
                if !made.duplicates.is_empty() {
                    self.find_forgotten(&row.service)?;
                }
                Ok(())
            }
            Err(SetupError::Store(error)) => Err(error.into()),
            Err(SetupError::TermsChanged) => self.setup_told(
                host,
                "its price or plan is no longer what you said yes to",
                &again,
            ),
            Err(SetupError::LimitReached) => self.setup_told(
                host,
                "this month's limit leaves no money for it",
                "Raise `monthly_limit_usd` and ask for a new yes, or wait for the next month.",
            ),
            Err(SetupError::DeadlineTooShort) => self.setup_told(
                host,
                "its service stops a machine before `worker_lease_secs` ends",
                "Set `[service] worker_lease_secs` at least ten minutes shorter than the \
                 service's longest deadline, or take a paid plan there.",
            ),
            Err(error) => {
                if let SetupError::Rental(Failure::Busy(wait)) = &error {
                    watch.retry_at = Some(self.now + busy_for(*wait));
                    self.store.put_machine_watch(row.id, &watch)?;
                }
                let now = self.store.rented_machine(row.id)?;
                let now = now.ok_or(StoreError::from(rusqlite::Error::QueryReturnedNoRows))?;
                if setup_stopped(&now.why) {
                    return self.setup_halted(&now);
                }
                eprintln!("yardd: making {}'s machine: {error:?}", shown_host(host));
                Ok(())
            }
        }
    }
}

pub(super) fn busy_for(wait: Option<u64>) -> i64 {
    wait.map_or(BUSY_WAIT, |secs| (secs as i64).saturating_mul(1000))
}

impl Look<'_> {
    /// One look at a machine being set up: keep it paid for and running, then
    /// take it as far through the steps as it goes.
    pub(super) fn set_up(mut self, read: &Result<Machine, Failure>) -> Result<(), PassError> {
        let machine = match read {
            Err(Failure::Gone) => return self.pass.leave(self.row, self.watch),
            Err(_) => None,
            Ok(machine) if matches!(machine.state, State::Unknown | State::Deleting) => None,
            Ok(machine) => Some(machine),
        };
        let Some(machine) = machine else {
            let since = *self.watch.no_answer_since.get_or_insert(self.pass.now);
            self.down(since)?;
            return self.save();
        };
        self.watch.no_answer_since = None;
        if machine.state != State::Failed && self.watch.down_since.take().is_some() {
            self.recovered()?;
        }
        if !self.wanted_up() {
            return self.halted(machine);
        }
        match machine.state {
            State::Failed => {
                self.failed(Some(machine))?;
                self.save()
            }
            State::Stopped => {
                self.first_start(Some(machine))?;
                self.save()
            }
            State::Up => {
                self.move_deadline(Some(machine))?;
                self.save()?;
                match self.waiting() {
                    true => Ok(()),
                    false => self.steps(false).map(|_| ()),
                }
            }
            _ => self.save(),
        }
    }

    /// Setup gave up, or the machine may not run now: see that it is stopped.
    fn halted(mut self, machine: &Machine) -> Result<(), PassError> {
        if setup_stopped(&self.row.why) {
            self.pass.setup_halted(&self.row)?;
        }
        if machine.state == State::Stopped {
            // The new yes was given meanwhile. No ticket wakes a machine that
            // is not set up, so the pass does.
            if self.row.why == PRICE_UP && self.priced(Some(machine)).is_ok() {
                return self.want(UP, PRICE_BACK.into());
            }
            return self.save();
        }
        self.save()?;
        if self.waiting() {
            return Ok(());
        }
        let secs = (self.pass.now / 1000) as u64;
        let stopped = steps::stopped(self.pass.store, self.rental.as_ref(), &self.row, secs);
        self.took(stopped).map(|_| ())
    }

    /// The two steps a sleep can undo, before the worker is waited for. Says
    /// whether the look is over.
    pub(super) fn woken(&mut self) -> Result<bool, PassError> {
        if self.pass.setup.is_none()
            || self.waiting()
            || !self.pass.rented_in_config(&self.row.host)
        {
            return Ok(false);
        }
        self.steps(true)
    }

    /// Run the steps, and read again what they or a command changed. Says
    /// whether the look is over: the machine is not wanted up any more.
    fn steps(&mut self, woken: bool) -> Result<bool, PassError> {
        let pass = self.pass;
        let Some(setting) = pass.setup else {
            return Ok(false);
        };
        let host = self.row.host.clone();
        let given = match pass.given(setting, &host) {
            Ok(given) => given,
            Err(why) => {
                pass.setup_told(&host, &why, "Set that up: yard tries again by itself.")?;
                return Ok(false);
            }
        };
        let terminal = format!("{} {}", self.rental.facts().terminal, self.id);
        let inputs = Inputs {
            email: &given.email,
            repo: &given.repo,
            commit: given.commit,
            token: &|repo, reads| (setting.token)(pass.config, repo, reads),
            network: given.network.as_ref(),
            reach: given.reach,
            url: &given.url,
            worker_token_days: pass.config.identity.worker_token_days,
            repos: &given.repos,
            toolchain: given.toolchain.as_deref(),
            tools: &given.tools,
            terminal: &terminal,
            connected: &|| pass.connected(&host),
            slot: &|| (setting.slot)(pass.config, pass.shared, &host),
        };
        let store = pass.store;
        let issued = |word: &str| !matches!(store.token_by_hash(&actor::hash(word)), Ok(None));
        let redactor = Redactor::from_config(pass.config, Box::new(issued));
        let secs = (pass.now / 1000) as u64;
        let run = match woken {
            true => steps::wake,
            false => steps::prepare,
        };
        let took = run(
            store,
            self.rental.as_ref(),
            self.row.id,
            secs,
            &inputs,
            &redactor,
        );
        let gone = || StoreError::from(rusqlite::Error::QueryReturnedNoRows);
        self.row = store.rented_machine(self.row.id)?.ok_or_else(gone)?;
        pass.shared.rest(&host, sleeping::rests(&self.row));
        if self.row.wanted == DELETED || self.row.leaving_step.is_some() {
            // A yes to delete waited for the step that was under way.
            pass.leave(self.row.clone(), self.watch.clone())?;
            return Ok(true);
        }
        self.took(took)?;
        let over = !self.wanted_up();
        if over {
            // Seen now: a `yard host rent` before the next look starts anew.
            self.new_stretch();
            self.save()?;
        }
        Ok(over)
    }

    /// Tell the person what setup's outcome asks of them.
    fn took(&mut self, outcome: Result<Outcome, SetupError>) -> Result<(), PassError> {
        let host = self.row.host.clone();
        let shown = shown_host(&host);
        match outcome {
            Ok(Outcome::Prepared) => {
                if !self.watch.started || self.watch.recovery != 0 {
                    self.watch.started = true;
                    self.watch.recovery = 0;
                    self.save()?;
                }
                let text = format!("{shown} is set up.");
                Ok(self.pass.end_told(&host, &[SETUP, SIGN_IN], &text)?)
            }
            Ok(Outcome::Running(_) | Outcome::NotUp(_)) => Ok(()),
            Ok(Outcome::SignIn { words }) => Ok(self.pass.tell(
                &host,
                SIGN_IN,
                format!("{shown} waits for you to sign in to the model tools"),
                &format!("{words} Yard stops the machine if nobody signs in within an hour."),
                &words,
            )?),
            Ok(Outcome::Failed { step, line }) => {
                eprintln!("yardd: setting up {shown}: {}: {line}", step.name());
                Ok(())
            }
            Ok(Outcome::Stopped { .. }) => {
                let text = format!("{shown}'s setup stopped.");
                self.pass.end_told(&host, &[SIGN_IN], &text)?;
                match setup_stopped(&self.row.why) {
                    true => self.pass.setup_halted(&self.row),
                    false => Ok(()),
                }
            }
            Err(SetupError::Store(error)) => Err(error.into()),
            Err(SetupError::Rental(Failure::Busy(wait))) => {
                self.watch.retry_at = Some(self.pass.now + busy_for(wait));
                self.save()
            }
            Err(error) => {
                eprintln!("yardd: setting up {shown}: {error:?}");
                Ok(())
            }
        }
    }
}
