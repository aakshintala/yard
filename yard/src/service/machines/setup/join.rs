//! What setup steps 3 to 9 check and do on a rented lane host (machines.md,
//! "First-time setup" and section 2). `steps.rs` runs them in order, counts
//! their failures and records the ones that pass.
//!
//! Edit it for: what one of those steps sends, and how a secret reaches the
//! machine. A secret is only ever standard input, to `put-secret.sh`.

use std::net::{IpAddr, SocketAddr};

use serde_json::json;

use super::SetupError;
use super::network::{self, Check, Probe};
use super::steps::{
    ACTION_SECS, CHECK_SECS, Ended, FOLDER, Host, Inputs, PUT_SECRET, STILL_RUNNING, UNPACK,
    command, shell,
};
use crate::ports::rental::{Failure, Input};
use crate::service::{actor, tokens};

const NETWORK: &str = include_str!("../../../../deploy/rented/network.sh");
const PROBE: &str = include_str!("../../../../deploy/rented/probe.py");
const TOKEN: &str = include_str!("../../../../deploy/rented/token.sh");
const SERVICES: &str = include_str!("../../../../deploy/rented/services.py");
const UNIT: &str = include_str!("../../../../deploy/rented/unit.sh");
const CLONES: &str = include_str!("../../../../deploy/rented/clones.sh");
const TOOLCHAIN: &str = include_str!("../../../../deploy/rented/toolchain.sh");
const LOGINS: &str = include_str!("../../../../deploy/rented/logins.sh");
const CHECK: &str = include_str!("../../../../deploy/rented/check.sh");
const LANES_SLICE: &str = include_str!("../../../../deploy/systemd/yard-lanes.slice");
const RUNNER_UNIT: &str = include_str!("../../../../deploy/systemd/yard-runner.service");
const WORKER_UNIT: &str = include_str!("../../../../deploy/systemd/yard-worker.service");

const JOIN_KEY_FILE: &str = "/run/yard-setup/join-key";
const WORKER_TOKEN_FILE: &str = "/run/yard-setup/worker-token";
const CLONE_TOKEN_FILE: &str = "/run/yard-setup/clone-token";
/// `unit.sh poll`: there is no such unit.
const NO_UNIT: i64 = 3;
const JOBS_PATH: &str = "/var/lib/yard-lane/.local/bin:/var/lib/yard-lane/.cargo/bin:\
                         /usr/local/bin:/usr/sbin:/usr/bin:/bin";
const PROFILE: &str = "export PATH=\"$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:\
                       /usr/sbin:/usr/bin:/bin\"\n";
const LANE_ENV: &str = "[Service]\nEnvironment=TMPDIR=/var/lib/yard-lane/tmp\n";

/// The addresses the network's rules are about.
#[derive(Debug, Clone, Copy)]
pub struct Reach {
    /// `yardd`'s own address on the private network.
    pub yardd: IpAddr,
    pub worker_port: u16,
    pub api_port: u16,
    /// A port `yardd` does not use, which the rules must block.
    pub denied_port: u16,
    /// Another device there, for the policy's own tests.
    pub other: IpAddr,
}

/// A model tool `yard-lane` must be signed in to.
#[derive(Debug, Clone)]
pub struct Tool {
    pub name: String,
    /// The command that exits 0 when signed in, such as `claude auth status`.
    /// `None` for a tool with no such command: yard cannot check it.
    pub status: Option<String>,
}

impl Host<'_> {
    fn put(&self, file: &str, secret: &str) -> Result<Ended, Failure> {
        let put = shell(PUT_SECRET, &[file]);
        self.run(&put, Input::new(secret), CHECK_SECS, Some(secret))
    }

    fn joined(&self) -> Result<Ended, Failure> {
        let check = shell(NETWORK, &["check", &self.row.label]);
        self.run(&check, Input::new(""), CHECK_SECS, None)
    }

    /// On the network, and held by its rules: a refusal from a port `yardd`
    /// does not use means the packet arrived, so the rules are open.
    pub(super) fn check_network(&self, reach: &Reach) -> Result<Ended, Failure> {
        let Reach {
            yardd,
            worker_port,
            api_port,
            denied_port,
            other,
        } = *reach;
        let Some(policy) = network::policy(yardd, worker_port, api_port, other, denied_port) else {
            return Ok(Ended::stop(
                "yardd's address and ports leave nothing to test the network's rules with",
                None,
            ));
        };
        let joined = self.joined()?;
        if joined.code != 0 {
            return Ok(joined);
        }
        let words = [
            yardd.to_string(),
            worker_port.to_string(),
            api_port.to_string(),
            denied_port.to_string(),
        ];
        let probe = command(
            "/usr/bin/python3 -I -c",
            PROBE,
            &words.each_ref().map(String::as_str),
        );
        let ended = self.run(&probe, Input::new(""), CHECK_SECS, None)?;
        if ended.code != 0 {
            return Ok(ended);
        }
        let found: Vec<Probe> = ended.stdout.split_whitespace().map(probed).collect();
        let [worker, api, denied] = found[..] else {
            return Ok(Ended::failed("the network probe gave no answer"));
        };
        Ok(match network::check(worker, api, denied) {
            Check::Passed => Ended::passed(),
            Check::RulesOpen => Ended::stop(
                &format!("the network's rules are open: port {denied_port} on {yardd} was reached"),
                Some(policy),
            ),
            Check::AllowedPortUnavailable => Ended {
                advice: Some(policy),
                ..Ended::failed(&format!(
                    "ports {worker_port} and {api_port} on {yardd} do not both answer"
                ))
            },
            Check::Inconclusive => Ended::failed(&format!(
                "port {denied_port} on {yardd} could not be tested, so the rules are not proven"
            )),
        })
    }

    pub(super) fn join(&self, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        // Joined already: what failed is the rules, which a key does not mend.
        if self.joined()?.code == 0 {
            return Ok(Ended::passed());
        }
        if self.joined_before {
            // Its identity is lost. The label is this yard's own, so the
            // entry under that name is this machine's.
            for device in inputs.network.find(&self.row.label)? {
                match inputs.network.remove(&device.id) {
                    Ok(()) | Err(Failure::Gone) => {}
                    Err(failure) => return Err(failure),
                }
            }
        }
        let key = inputs.network.join_key()?;
        let sent = self.put(JOIN_KEY_FILE, key.expose())?;
        if sent.code != 0 {
            return Ok(sent);
        }
        let act = shell(NETWORK, &["act", &self.row.label, JOIN_KEY_FILE]);
        self.run(&act, Input::new(""), ACTION_SECS, Some(key.expose()))
    }

    /// Whether the machine holds a token `yardd` still takes `secs` from now.
    /// The sums go as standard input too: nothing about a token is on record.
    pub(super) fn check_token(&self, secs: u32) -> Result<Ended, SetupError> {
        let live = tokens::rented_hashes(self.store, &self.row.host, secs)?;
        let check = shell(TOKEN, &["check"]);
        Ok(self.run(&check, Input::new(&live.join("\n")), CHECK_SECS, None)?)
    }

    pub(super) fn give_token(&self, days: u32) -> Result<Ended, SetupError> {
        let token = tokens::issue_rented(self.store, &self.row.host, days, &self.row.question)
            .map_err(|error| SetupError::Token(error.to_string()))?;
        let sent = self.put(WORKER_TOKEN_FILE, &token)?;
        if sent.code != 0 {
            return Ok(sent);
        }
        let act = shell(TOKEN, &["act", WORKER_TOKEN_FILE]);
        Ok(self.run(&act, Input::new(""), CHECK_SECS, Some(&token))?)
    }

    pub(super) fn services(&self, mode: &str, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        let units = "/etc/systemd/system";
        let config = worker_toml(&self.row.host, inputs);
        let told = json!({
            "files": [
                ["/etc/yard/worker.toml", config, "root:yard-worker", "640"],
                [format!("{units}/yard-lanes.slice"), LANES_SLICE, "root:root", "644"],
                [format!("{units}/yard-runner.service"), RUNNER_UNIT, "root:root", "644"],
                [format!("{units}/yard-worker.service"), WORKER_UNIT, "root:root", "644"],
                [format!("{units}/yard-runner.service.d/lane-env.conf"), LANE_ENV, "root:root", "644"],
            ],
            "profile": PROFILE,
        });
        let command = command("/usr/bin/python3 -I -c", SERVICES, &[mode]);
        self.run(&command, Input::new(&told.to_string()), CHECK_SECS, None)
    }

    pub(super) fn check_clones(&self, repos: &[String]) -> Result<Ended, Failure> {
        let mut words = vec!["check"];
        words.extend(repos.iter().map(String::as_str));
        let checked = self.run(&shell(CLONES, &words), Input::new(""), CHECK_SECS, None)?;
        self.clear_checked_unit("clones", checked)
    }

    pub(super) fn clone(&self, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        let repos = inputs.repos.iter().map(String::as_str);
        self.unit("clones", &[("clones.sh", CLONES)], |file| {
            // A token reaches one repo, so one a line, in the repos' order.
            let reads = json!({"contents": "read"});
            let tokens = inputs.repos.iter().map(|repo| (inputs.token)(repo, &reads));
            let tokens = tokens.collect::<Result<Vec<_>, _>>()?;
            let sent = self.put(CLONE_TOKEN_FILE, &tokens.join("\n"))?;
            let mut words = vec![file("clones.sh"), "run".into(), CLONE_TOKEN_FILE.into()];
            words.extend(repos.map(String::from));
            Ok(match sent.code {
                0 => Ok(words),
                _ => Err(sent),
            })
        })
    }

    pub(super) fn check_toolchain(&self, script: Option<&str>) -> Result<Ended, Failure> {
        let Some(script) = script else {
            return Ok(Ended::passed());
        };
        let check = shell(TOOLCHAIN, &["check", &actor::hash(script)]);
        let checked = self.run(&check, Input::new(""), CHECK_SECS, None)?;
        self.clear_checked_unit("toolchain", checked)
    }

    /// A successful check can precede a unit's exit. Do not advance until
    /// it has stopped, and clear its result before a later attempt needs it.
    fn clear_checked_unit(&self, step: &str, checked: Ended) -> Result<Ended, Failure> {
        if checked.code != 0 {
            return Ok(checked);
        }
        let polled = self.run(
            &shell(UNIT, &["poll", step]),
            Input::new(""),
            CHECK_SECS,
            None,
        )?;
        if polled.code == STILL_RUNNING {
            Ok(polled)
        } else {
            Ok(checked)
        }
    }

    pub(super) fn toolchain(&self, script: &str) -> Result<Ended, Failure> {
        let files = [("toolchain.sh", TOOLCHAIN), ("theirs", script)];
        self.unit("toolchain", &files, |file| {
            Ok(Ok(vec![
                file("toolchain.sh"),
                "run".into(),
                actor::hash(script),
                file("theirs"),
            ]))
        })
    }

    /// Run `step`'s script in a unit of its own, because it can outlast one
    /// command. `words` gives the script and its arguments, and is asked only
    /// when the unit is really to start.
    fn unit(
        &self,
        step: &str,
        files: &[(&str, &str)],
        words: impl FnOnce(&dyn Fn(&str) -> String) -> Result<Result<Vec<String>, Ended>, Failure>,
    ) -> Result<Ended, Failure> {
        let poll = shell(UNIT, &["poll", step]);
        let ended = self.run(&poll, Input::new(""), CHECK_SECS, None)?;
        if ended.code != NO_UNIT {
            return Ok(ended);
        }
        let folder = format!("{FOLDER}/{step}");
        let texts = json!(files.iter().map(|(_, text)| text).collect::<Vec<_>>()).to_string();
        let mut names = vec![folder.as_str()];
        names.extend(files.iter().map(|(name, _)| name));
        let unpack = command("/usr/bin/python3 -I -c", UNPACK, &names);
        let sent = self.run(&unpack, Input::new(&texts), CHECK_SECS, None)?;
        if sent.code != 0 {
            return Ok(sent);
        }
        let words = match words(&|name| format!("{folder}/{name}"))? {
            Ok(words) => words,
            Err(ended) => return Ok(ended),
        };
        let mut all = vec!["start", step];
        all.extend(words.iter().map(String::as_str));
        let started = self.run(&shell(UNIT, &all), Input::new(""), CHECK_SECS, None)?;
        Ok(match started.code {
            0 => Ended {
                code: STILL_RUNNING,
                ..started
            },
            _ => started,
        })
    }

    pub(super) fn check_logins(&self, tools: &[Tool]) -> Result<Ended, Failure> {
        let mut asks: Vec<&str> = tools.iter().filter_map(|t| t.status.as_deref()).collect();
        // A tool with no such command waits for the person's own word.
        if tools.iter().any(|tool| tool.status.is_none()) {
            asks.push("--person-says");
        }
        if asks.is_empty() {
            return Ok(Ended::passed());
        }
        // Each question may take 20 seconds.
        self.run(&shell(LOGINS, &asks), Input::new(""), ACTION_SECS, None)
    }

    /// The manual checks of INSTALL.md section 9, then the two only `yardd`
    /// can make: the worker is connected, and a build slot runs.
    pub(super) fn check_all(&self, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        let here = shell(CHECK, &["check"]);
        let here = self.run(&here, Input::new(""), CHECK_SECS, None)?;
        if here.code != 0 {
            return Ok(here);
        }
        let logins = self.check_logins(inputs.tools)?;
        if logins.code != 0 {
            return Ok(logins);
        }
        if !(inputs.connected)() {
            return Ok(Ended::failed("the worker has not connected to yardd"));
        }
        Ok(match (inputs.slot)() {
            Ok(()) => Ended::passed(),
            Err(words) => Ended::failed(&self.last_line(&words, None)),
        })
    }

    pub(super) fn wait(&self) -> Result<Ended, Failure> {
        self.run(&shell(CHECK, &["wait"]), Input::new(""), CHECK_SECS, None)
    }
}

fn probed(word: &str) -> Probe {
    match word {
        "connected" => Probe::Connected,
        "refused" => Probe::Refused,
        "timed-out" => Probe::TimedOut,
        _ => Probe::Other,
    }
}

/// The host's `worker.toml`. It names the token's file and holds no token.
pub(super) fn worker_toml(host: &str, inputs: &Inputs<'_>) -> String {
    let yardd = SocketAddr::new(inputs.reach.yardd, inputs.reach.worker_port).to_string();
    let lines = [
        ("yardd", yardd.as_str()),
        ("url", inputs.url),
        ("host", host),
        ("token_file", "/var/lib/yard-worker/worker.token"),
        ("yard", "/usr/local/bin/yard"),
        ("state", "/var/lib/yard-lane/jobs"),
        ("check_tmp", "/var/lib/yard-lane/tmp"),
        ("clones", "/var/lib/yard-lane/clones"),
        ("worktrees", "/var/lib/yard-lane/worktrees"),
        ("path", JOBS_PATH),
        ("runner", "/run/yard-runner/runner.sock"),
        ("lease", "/var/lib/yard-worker/lease"),
        ("bare", "/var/lib/yard-worker/bare"),
    ];
    // A JSON string is a TOML one too.
    let line = |(key, value): (&str, &str)| format!("{key} = {}\n", json!(value));
    lines.into_iter().map(line).collect()
}
