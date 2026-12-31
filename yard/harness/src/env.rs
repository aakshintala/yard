//! What a model job's process is started with: an empty environment and the
//! names listed here, one list per harness (`docs/design/harness.md`, "A
//! job's environment"). This file holds those lists and nothing else is
//! passed on from the parent. Edit it to add a name.

use crate::Driver;
use std::ffi::OsString;
use std::process::Command;

/// The names the runner set on the supervisor for this job (the order's own,
/// a repo's `check_env` entries, a tool's skills), comma-separated. They are
/// yard's own settings, so they pass whatever they are called.
pub const SET_BY_YARD: &str = "YARD_SET_ENV";

/// System basics, what yard sets itself, build settings, and proxy and
/// certificate settings: every harness that is started as a process.
const COMMON: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "SHELL",
    "LANG",
    "TZ",
    "TERM",
    "TMPDIR",
    // yard's own
    SET_BY_YARD,
    "YARD_ACTIVATION",
    "YARD_CHECK_ID",
    "YARD_CONFIG",
    "YARD_DELEGATED",
    "YARD_FIBER_SESSION",
    "YARD_GIT_TOKEN",
    "YARD_JOB",
    "YARD_OUTPUT_DIR",
    "YARD_SLOT_HELPER",
    "YARD_SLOT_JOB",
    "YARD_SLOT_JOB_FILE",
    "YARD_SLOT_WAITS",
    "YARD_TOKEN",
    "YARD_TOKEN_FILE",
    "YARD_TOOLS",
    "YARD_URL",
    "YARD_WORKTREE",
    "DELEGATE_JOB_ID",
    "DELEGATE_JOB_CHAIN",
    "PYTHONDONTWRITEBYTECODE",
    // the git settings yard gives a job (the pairs are in `FAMILIES`)
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_COUNT",
    "GIT_ALLOW_PROTOCOL",
    "GIT_TERMINAL_PROMPT",
    "GIT_OPTIONAL_LOCKS",
    // build settings (the families are in `BUILD_FAMILIES`)
    "RUSTC",
    "RUSTFLAGS",
    "RUSTDOCFLAGS",
    "CC",
    "CXX",
    "SDKROOT",
    "DEVELOPER_DIR",
    "MACOSX_DEPLOYMENT_TARGET",
    // proxy and certificates
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "GIT_SSL_CAINFO",
];

const FAMILIES: &[&str] = &["LC_", "XDG_", "GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"];

/// Families of build settings. A name in one that looks like a secret
/// (`CARGO_REGISTRY_TOKEN`) is still left out.
const BUILD_FAMILIES: &[&str] = &[
    "CARGO_", "RUSTUP_", "RUSTC_", "SCCACHE_", "NEXTEST_", "RUST_",
];
const SECRETS: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "ACCESS_KEY"];

const CLAUDE_SIGN_IN: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CONFIG_DIR",
];
/// Grok Build signs in from a file under `HOME`. `XAI_API_KEY` is left out on
/// purpose: a key may bill at API prices.
const GROK_SIGN_IN: &[&str] = &[];
const ANTIGRAVITY_SIGN_IN: &[&str] = &["GEMINI_API_KEY"];
/// Codex uses the host login; an API key is not passed to its process.
const CODEX_SIGN_IN: &[&str] = &["CODEX_HOME"];

/// Fiber's hub starts its sessions and signs them in itself. These are the
/// only names of the job's environment a session is given.
pub(crate) const FIBER_SESSION: &[&str] = &[
    "RUST_TEST_THREADS",
    "TMPDIR",
    "YARD_FIBER_SESSION",
    "YARD_TOOLS",
    "PATH",
    "PYTHONDONTWRITEBYTECODE",
    "YARD_URL",
    "YARD_CONFIG",
    "YARD_TOKEN_FILE",
    "YARD_TOKEN",
    "YARD_WORKTREE",
    "YARD_SLOT_WAITS",
    "YARD_SLOT_JOB_FILE",
];

/// What a job's supervisor reads itself, beyond the system and yard names.
const SUPERVISOR: &[&str] = &["FIBER_HOME"];

/// The names the runner left out of the supervisor's environment,
/// comma-separated, for the job's log.
pub const LEFT_OUT: &str = "YARD_DROPPED_ENV";

fn common(name: &str) -> bool {
    COMMON.contains(&name)
        || FAMILIES.iter().any(|family| name.starts_with(family))
        || BUILD_FAMILIES.iter().any(|family| name.starts_with(family))
            && !SECRETS.iter().any(|secret| name.contains(secret))
}

fn sign_in(driver: Driver) -> &'static [&'static str] {
    match driver {
        Driver::Claude => CLAUDE_SIGN_IN,
        Driver::Grok => GROK_SIGN_IN,
        Driver::Antigravity => ANTIGRAVITY_SIGN_IN,
        Driver::Codex => CODEX_SIGN_IN,
        Driver::Pi => &[],
        // Its sessions are signed in by the hub.
        Driver::Fiber => &[],
    }
}

fn listed(driver: Driver, name: &str) -> bool {
    match driver {
        Driver::Fiber => FIBER_SESSION.contains(&name),
        _ => sign_in(driver).contains(&name) || common(name),
    }
}

/// Whether a parent variable is passed on. `set_by_yard` is the value of
/// [`SET_BY_YARD`] for a job yard started, else empty.
fn passes(driver: Driver, name: &str, set_by_yard: &str) -> bool {
    listed(driver, name) || set_by_yard.split(',').any(|set| set == name)
}

fn set_by_yard() -> String {
    std::env::var(SET_BY_YARD).unwrap_or_default()
}

fn apply(driver: Driver, command: &mut Command, set_by_yard: &str) {
    command.env_clear();
    command.envs(
        std::env::vars_os()
            .filter(|(name, _)| passes(driver, &name.to_string_lossy(), set_by_yard)),
    );
}

/// Empty `command`'s environment and give it what `driver`'s list takes from
/// this process's. Call it before setting anything else on the command.
/// [`SET_BY_YARD`] is not honoured: this is for a caller that is not a job's
/// supervisor, whose environment yard did not build.
pub fn clean(driver: Driver, command: &mut Command) {
    apply(driver, command, "");
}

/// [`clean`] in a job's supervisor, where the runner's [`SET_BY_YARD`] names
/// pass too.
pub(crate) fn clean_for_job(driver: Driver, command: &mut Command) {
    apply(driver, command, &set_by_yard());
}

/// Empty the environment of a job's supervisor and give it what it and its
/// harness take from `parent`, the runner's. `driver` is `None` for a name
/// yard has no driver for. Gives the names left out, for [`LEFT_OUT`]. Call
/// it before setting anything else on the command.
pub fn clean_supervisor(
    driver: Option<Driver>,
    command: &mut Command,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<String> {
    command.env_clear();
    let mut left_out = Vec::new();
    for (name, value) in parent {
        let text = name.to_string_lossy();
        if common(&text)
            || SUPERVISOR.contains(&&*text)
            || driver.is_some_and(|driver| sign_in(driver).contains(&&*text))
        {
            command.env(name, value);
        } else if text != LEFT_OUT {
            left_out.push(text.into_owned());
        }
    }
    left_out
}

/// The names a job of `driver` is not given, sorted and without values, for
/// the job's log. `given` is what the launch sets itself (`Spec::env`). For
/// Fiber they are those of `given` a session is not sent.
pub fn dropped(driver: Driver, given: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = if driver == Driver::Fiber {
        given
            .iter()
            .map(|(name, _)| name.clone())
            .filter(|name| !listed(driver, name))
            .collect()
    } else {
        let set = set_by_yard();
        std::env::vars_os()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .filter(|name| !passes(driver, name, &set))
            .filter(|name| given.iter().all(|(given, _)| given != name))
            .collect()
    };
    // What the runner already left out, unless it then set the name itself.
    let left_out = std::env::var(LEFT_OUT).unwrap_or_default();
    names.extend(
        left_out
            .split(',')
            .filter(|name| !name.is_empty() && std::env::var_os(name).is_none())
            .map(String::from),
    );
    names.retain(|name| name != LEFT_OUT);
    names.sort();
    names.dedup();
    names
}
