//! A fake of `deploy/yard-update.py` for one host: it takes the requests in
//! a test's folder and answers them by the helper's own rules, installing
//! nothing.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::{Helper, NOT_THE_PREVIOUS};
use crate::testing::{TempDir, command};

/// Why a fake helper puts the old build back after an install.
pub(crate) const RUNNER_FAILED: &str = "the runner did not stay up";

/// How the services a lane host's install started do in the time the helper
/// watches them for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Services {
    /// They stay up: the install ends at once.
    #[default]
    Up,
    /// The helper still watches them: its answer stays `working`.
    Watched,
    /// The runner failed: the helper puts the old build back.
    RunnerFailed,
}

/// The builds of one fake host.
#[derive(Debug, Clone, Default)]
pub(crate) struct Host {
    pub(crate) installed: String,
    pub(crate) previous: Option<String>,
    pub(crate) fetched: BTreeSet<String>,
    /// Whether it is yardd's own host: an install then waits for a `keep` or
    /// an `undo`.
    pub(crate) yardds: bool,
    /// The reason every `fetch` is refused with, if any.
    pub(crate) no_fetch: Option<String>,
    /// The reason every `install` is refused with, if any.
    pub(crate) no_install: Option<String>,
    /// Warning returned when a review worker was left out.
    pub review_warning: Option<String>,
    /// What an install that is not on yardd's own host waits on.
    pub(crate) services: Services,
    /// Every request taken, in order.
    pub(crate) taken: Vec<Value>,
    /// Whether a `fetch` is done by the real `deploy/yard-update.py`.
    pub(crate) real_fetch: bool,
    /// The `Authorization` headers the real helper sent GitHub.
    pub(crate) sent: Vec<String>,
}

impl Host {
    pub(crate) fn on(installed: &str, previous: Option<&str>) -> Host {
        Host {
            installed: installed.to_string(),
            previous: previous.map(str::to_string),
            ..Host::default()
        }
    }

    /// Have the real helper do the `fetch` that `request` is, the file as it
    /// was written: its outcome and reason.
    fn fetch_for_real(&mut self, request: &[u8]) -> (&'static str, String) {
        let root = TempDir::new("update-helper", "fetch");
        let dir = root.join("request");
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        fs::write(dir.join("request.json"), request).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/fetch_fixture.py");
        let run = command("python3")
            .args(["-I", "-B"])
            .arg(script)
            .arg(&*root)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let said: Value = serde_json::from_slice(&run.stdout).unwrap();
        self.sent = serde_json::from_value(said["sent"].clone()).unwrap();
        if said["result"]["outcome"] != "fetched" {
            let reason = said["result"]["reason"].as_str().unwrap();
            return ("refused", reason.to_string());
        }
        let commit = said["result"]["commit"].as_str().unwrap();
        self.fetched.insert(commit.to_string());
        ("fetched", String::new())
    }

    /// Do `request`: its outcome and reason.
    fn done(&mut self, request: &Value) -> (&'static str, String) {
        let commit = request["commit"].as_str().unwrap_or_default().to_string();
        match request["action"].as_str().unwrap() {
            "install" if self.no_install.is_some() => {
                return ("refused", self.no_install.clone().unwrap());
            }
            "fetch" | "fetch_release" => {
                if let Some(reason) = &self.no_fetch {
                    return ("refused", reason.clone());
                }
                if !self.fetched.insert(commit) {
                    return ("refused", "build already staged".to_string());
                }
                return ("fetched", String::new());
            }
            "install" if !self.fetched.contains(&commit) => {
                let reason = "build not fetched in the last 24 hours";
                return ("refused", reason.to_string());
            }
            "previous" if self.installed != commit && self.previous.as_ref() != Some(&commit) => {
                return ("refused", NOT_THE_PREVIOUS.to_string());
            }
            "keep" if self.yardds => return ("installed", String::new()),
            "undo" if self.yardds => {
                let old = self.previous.clone().unwrap();
                self.previous = Some(std::mem::replace(&mut self.installed, old));
                return ("restored", "yardd asked for it".to_string());
            }
            "install" | "previous" => {}
            other => panic!("the fake helper does no {other}"),
        }
        if self.installed != commit {
            self.previous = Some(std::mem::replace(&mut self.installed, commit));
        }
        match self.yardds {
            true => ("answering", String::new()),
            false => (
                "installed",
                if request["review_left_out"] == true {
                    self.review_warning.clone().unwrap_or_default()
                } else {
                    String::new()
                },
            ),
        }
    }
}

/// Write what the helper's `state.json` says of `host`'s builds.
fn save(helper: &Helper, host: &Host) {
    let state = json!({
        "installed": host.installed, "previous": host.previous, "slot": 0, "operation": null,
    });
    let staged = helper.dir.join(".state");
    fs::write(&staged, state.to_string()).unwrap();
    fs::rename(&staged, helper.dir.join("state.json")).unwrap();
}

/// A fake helper that runs until dropped.
pub(crate) struct FakeHelper {
    pub(crate) helper: Helper,
    pub(crate) host: Arc<Mutex<Host>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeHelper {
    /// A helper in `dir` on a host with `host`'s builds. `restarted` is
    /// called with the commit of each build it puts in place, before the
    /// result says so, as the services restart before it.
    pub(crate) fn start(
        dir: &Path,
        host: Host,
        restarted: impl Fn(&str) + Send + 'static,
    ) -> FakeHelper {
        fs::create_dir_all(dir.join("request")).unwrap();
        let helper = Helper {
            dir: dir.to_path_buf(),
            every: Duration::from_millis(5),
            limit: crate::testing::wait::bound(),
        };
        save(&helper, &host);
        let host = Arc::new(Mutex::new(host));
        let stop = Arc::new(AtomicBool::new(false));
        let (us, state, stopped) = (helper.clone(), host.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                take(&us, &state, &stopped, &restarted);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        FakeHelper {
            helper,
            host,
            stop,
            thread: Some(thread),
        }
    }

    /// The `action` and `id` of each request taken.
    pub(crate) fn taken(&self) -> Vec<(String, String)> {
        let text = |value: &Value| value.as_str().unwrap().to_string();
        self.host
            .lock()
            .unwrap()
            .taken
            .iter()
            .map(|request| (text(&request["action"]), text(&request["id"])))
            .collect()
    }
}

impl Drop for FakeHelper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Wait while the services of an install on `host` are watched. When the
/// runner failed, put the old build back: its commit.
fn watched(helper: &Helper, host: &Mutex<Host>, stopped: &AtomicBool) -> Option<String> {
    while !stopped.load(Ordering::SeqCst) {
        let mut host = host.lock().unwrap();
        match host.services {
            Services::Up => return None,
            Services::Watched => {}
            Services::RunnerFailed => {
                let old = host.previous.clone().unwrap();
                host.previous = Some(std::mem::replace(&mut host.installed, old));
                save(helper, &host);
                return Some(host.installed.clone());
            }
        }
        drop(host);
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

fn take(helper: &Helper, host: &Mutex<Host>, stopped: &AtomicBool, restarted: &dyn Fn(&str)) {
    let file = helper.request_file();
    let Ok(text) = fs::read(&file) else { return };
    fs::remove_file(&file).unwrap();
    let request: Value = serde_json::from_slice(&text).unwrap();
    let last = helper.answer().ok().and_then(|answer| answer.id);
    if last.as_deref() == request["id"].as_str() {
        return;
    }
    let (outcome, reason, before, running) = {
        let mut host = host.lock().unwrap();
        host.taken.push(request.clone());
        let before = host.installed.clone();
        let (outcome, reason) = match host.real_fetch && request["action"] == "fetch" {
            true => host.fetch_for_real(&text),
            false => host.done(&request),
        };
        save(helper, &host);
        (outcome, reason, before, host.installed.clone())
    };
    // The new yardd ran unconfirmed for a minute.
    let from = (outcome == "restored").then_some(1_800_000_000_i64);
    let answer = |outcome: &str, reason: &str, running: &str| {
        let text = json!({
            "id": request["id"], "action": request["action"], "commit": request["commit"],
            "outcome": outcome, "reason": reason, "running": running,
            "from": from, "to": from.map(|from| from + 60),
        });
        let staged = helper.dir.join(".result");
        fs::write(&staged, text.to_string()).unwrap();
        fs::rename(&staged, helper.result_file()).unwrap();
    };
    let keeps = request["action"] == "keep";
    if matches!(outcome, "installed" | "answering" | "restored") && !keeps {
        answer("working", "", &before);
        restarted(&running);
    }
    if outcome == "installed"
        && request["action"] == "install"
        && let Some(old) = watched(helper, host, stopped)
    {
        restarted(&old);
        answer("restored", RUNNER_FAILED, &old);
        return;
    }
    answer(outcome, &reason, &running);
}
