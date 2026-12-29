//! What a model job's process is started with: an empty environment and the
//! names listed here, one list per harness (`docs/design/harness.md`, "A
//! job's environment"). This file holds those lists and nothing else is
//! passed on from the parent. Edit it to add a name.

use crate::Driver;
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

fn listed(driver: Driver, name: &str) -> bool {
    let (common, sign_in) = match driver {
        Driver::Claude => (true, CLAUDE_SIGN_IN),
        Driver::Grok => (true, GROK_SIGN_IN),
        Driver::Antigravity => (true, ANTIGRAVITY_SIGN_IN),
        Driver::Fiber => (false, FIBER_SESSION),
    };
    sign_in.contains(&name)
        || common
            && (COMMON.contains(&name)
                || FAMILIES.iter().any(|family| name.starts_with(family))
                || BUILD_FAMILIES.iter().any(|family| name.starts_with(family))
                    && !SECRETS.iter().any(|secret| name.contains(secret)))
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
    names.sort();
    names.dedup();
    names
}
