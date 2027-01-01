//! What the `yard` command sends, `[console]` and `[service]`.

use super::*;

/// What the `yard` command sends with each request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Client {
    /// A file holding this caller's token, read when `YARD_TOKEN` is unset.
    #[serde(default)]
    pub(crate) token_file: Option<PathBuf>,
    /// Optional: the address of `yardd`'s network API, such as
    /// `https://box.example.ts.net`. Set, the CLI asks it instead of the
    /// socket; `YARD_URL` comes before it. `https`, or `http` to a loopback
    /// address only (see [`check_url`]).
    #[serde(default, deserialize_with = "client_url")]
    pub(crate) url: Option<String>,
}

fn client_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let url = String::deserialize(deserializer)?;
    check_url(&url).map_err(|message| D::Error::custom(format!("[client] url: {message}")))?;
    Ok(Some(url))
}

/// Whether the CLI may send a token to `url`: `https://<host>`, or
/// `http://` to a loopback address, where nothing on the network can read
/// the request. Anything else is refused before a token is sent.
pub(crate) fn check_url(url: &str) -> Result<(), String> {
    let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(format!("{url} is not an https or http URL")),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("{url} names no host, or carries a user name"));
    }
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match secure || loopback {
        true => Ok(()),
        false => Err(format!(
            "{url} is plain http to a host that is not loopback; the token would cross the \
             network unencrypted: use https"
        )),
    }
}

/// The console `yardd` serves over HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Console {
    /// The address it listens on. Loopback only until the console has sign-in.
    #[serde(deserialize_with = "loopback")]
    pub listen: std::net::SocketAddr,
    /// Optional: the origin a proxy serves the console under, such as
    /// `https://box.example.ts.net`. Its host is accepted in `Host`, and it
    /// in `Origin`, beside the listen address and `localhost`.
    #[serde(default, deserialize_with = "origin")]
    pub origin: Option<String>,
    /// The WebAuthn relying party id of the owner's passkeys: the host of
    /// `origin`, or a parent domain of it. It needs `origin`, which must
    /// then be `https`, or `http` on `localhost`; `yardd` checks both at
    /// start. Absent, the console takes no writes.
    #[serde(default)]
    pub(crate) rp_id: Option<String>,
    /// Days a sign-in lasts before the owner signs in again.
    #[serde(default = "session_days")]
    pub(crate) session_days: u32,
    /// Whether a keep-list answer, `pause`, `resume` and each action button
    /// need a fresh passkey assertion (identities.md section 4). Off, they
    /// run on the session and a one-use challenge.
    #[serde(default)]
    pub(crate) signed_writes: bool,
    /// The role that places the owner's new threads, and that opens
    /// streams and places threads beside the owner. Unset, the role
    /// `[tickets] unknown_filer` names; read it through
    /// [`crate::config::Config::triage`].
    #[serde(default)]
    pub(crate) triage: Option<String>,
    /// The role that reads the owner's reply to a post from `yardd` when
    /// the thread's ticket has no open park taken by a role (console-api.md
    /// Amendment 14). Absent, the role `[tickets] unknown_filer` names.
    #[serde(default)]
    pub(crate) yardd_replies_to: Option<String>,
    /// The role the app's reports of a launch that ended badly go to
    /// (console-api.md, "The app's reports"). Absent, `yardd` refuses them
    /// and the app keeps them.
    #[serde(default)]
    pub(crate) app_reports: Option<String>,
    /// Lines of a workflow file's diff a permissions question draws first;
    /// the rest opens in place. At least 20.
    #[serde(default = "workflow_diff_max_lines")]
    pub(crate) workflow_diff_max_lines: usize,
    /// Minutes a post a role owes on may wait before System calls the role
    /// silent (console-api.md Amendment 23, "A silent role"). 10 to 1440;
    /// default 120.
    #[serde(default = "silent_minutes")]
    pub(crate) silent_minutes: u32,
    /// Minutes a running job may run before System calls it stuck
    /// (`docs/design/settings.md`); at least 5.
    #[serde(default = "stuck_minutes")]
    pub(crate) stuck_minutes: u32,
    /// The command that starts `yardd`, which System shows while `yardd` is
    /// not answering (console-api.md Amendment 23). A kept setting; with
    /// none the page names no command.
    #[serde(default)]
    pub(crate) start_command: Option<String>,
    /// Whether pages are shown (`docs/design/pages.md`). Off, no live page
    /// is listed or answered and none of their queries runs. Default on.
    #[serde(default = "pages")]
    pub(crate) pages: bool,
    /// The largest file a post may carry, in bytes (console-api.md,
    /// Amendment 2026-12-06 (12)). Default 10 MB.
    #[serde(default = "file_max_bytes")]
    pub(crate) file_max_bytes: u64,
    /// The most `files/` may hold, in bytes. Default 5 GB.
    #[serde(default = "files_max_total_bytes")]
    pub(crate) files_max_total_bytes: u64,
    /// The kinds of file a post takes, by word: `png`, `jpeg`, `webp`,
    /// `gif`, `pdf`, `html`, `svg`, `markdown`, `csv`, `json`, `text`.
    /// Default all of them.
    #[serde(default = "file_kinds", deserialize_with = "file_kinds_of")]
    pub(crate) file_kinds: Vec<crate::store::FileKind>,
    /// The hosts a file shown in the viewer may load scripts, styles and
    /// fonts from, over https, matched exactly: each a bare host name
    /// ([`check_host_name`]). Default `cdnjs.cloudflare.com`.
    #[serde(default = "file_script_hosts", deserialize_with = "script_hosts")]
    pub(crate) file_script_hosts: Vec<String>,
    /// The time zone, an IANA name such as `Europe/Berlin`, that the times
    /// on a card from `yardd` are written in (console-api.md Amendment 14).
    /// Absent, the time zone of the host `yardd` runs on. `yardd` refuses to
    /// start on a name the system's zone database does not hold.
    #[serde(default)]
    pub(crate) time_zone: Option<String>,
    /// The app identifiers `GET /.well-known/apple-app-site-association`
    /// lists under `webcredentials`, so a device lets the Yard app use the
    /// console's passkey (app.md, Sign-in). Empty, that path is 404.
    #[serde(default)]
    pub(crate) app_ids: Vec<String>,
    /// The push services a notification subscription's endpoint may be on,
    /// each a bare host name matched exactly (console-api.md, Amendment
    /// 2026-12-05 (9)). Default Apple's, Google's and Mozilla's.
    #[serde(default = "push_hosts", deserialize_with = "push_hosts_of")]
    pub(crate) push_hosts: Vec<String>,
    /// The contact the push services are told for the sender: a `mailto:`
    /// address or an `https` URL. No default: setting it is the owner's
    /// step, and notifications cannot be turned on until it is set.
    #[serde(default, deserialize_with = "push_contact_of")]
    pub(crate) push_contact: Option<String>,
    /// Apple's push service (app.md, Notifications): the key file, its key
    /// id, the team and the app's topic. No default; while any is unset
    /// nothing is sent to the app. The path is never shown.
    #[serde(default)]
    pub(crate) apns_key_file: Option<PathBuf>,
    #[serde(default)]
    pub(crate) apns_key_id: Option<String>,
    #[serde(default)]
    pub(crate) apns_team_id: Option<String>,
    #[serde(default)]
    pub(crate) apns_topic: Option<String>,
}

/// `[console] push_hosts` when none is given.
pub(crate) const DEFAULT_PUSH_HOSTS: &[&str] = &[
    "web.push.apple.com",
    "fcm.googleapis.com",
    "updates.push.services.mozilla.com",
    crate::push::apns::PRODUCTION_HOST,
    crate::push::apns::SANDBOX_HOST,
];

fn push_hosts() -> Vec<String> {
    DEFAULT_PUSH_HOSTS
        .iter()
        .map(|host| host.to_string())
        .collect()
}

fn push_hosts_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    use serde::de::Error;
    let hosts = Vec::<String>::deserialize(deserializer)?;
    for host in &hosts {
        check_host_name(host).map_err(|why| {
            D::Error::custom(format!(
                "[console] push_hosts holds {host:?}, not a bare host name: {why}"
            ))
        })?;
    }
    Ok(hosts)
}

fn push_contact_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let contact = String::deserialize(deserializer)?;
    let well_formed = match contact.split_once(':') {
        Some(("mailto", rest)) => rest.contains('@') && !rest.contains(char::is_whitespace),
        Some(("https", rest)) => rest.starts_with("//") && !rest.contains(char::is_whitespace),
        _ => false,
    };
    if !well_formed {
        return Err(D::Error::custom(format!(
            "[console] push_contact is {contact:?}: give a mailto: address or an https URL"
        )));
    }
    Ok(Some(contact))
}

fn pages() -> bool {
    true
}

fn file_max_bytes() -> u64 {
    crate::store::FileLimits::default().max_bytes
}

fn files_max_total_bytes() -> u64 {
    crate::store::FileLimits::default().max_total
}

fn file_kinds() -> Vec<crate::store::FileKind> {
    crate::store::FileKind::ALL.to_vec()
}

/// `[console] file_script_hosts` when none is given.
pub(crate) const DEFAULT_FILE_SCRIPT_HOSTS: &[&str] = &["cdnjs.cloudflare.com"];

pub(super) fn file_script_hosts() -> Vec<String> {
    DEFAULT_FILE_SCRIPT_HOSTS
        .iter()
        .map(|host| host.to_string())
        .collect()
}

fn file_kinds_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<crate::store::FileKind>, D::Error> {
    use serde::de::Error;
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|word| {
            crate::store::FileKind::from_word(word).ok_or_else(|| {
                D::Error::custom(format!(
                    "[console] file_kinds holds {word:?}, not a kind: the kinds are {}",
                    crate::store::FileKind::ALL
                        .map(|kind| kind.word())
                        .join(", ")
                ))
            })
        })
        .collect()
}

fn script_hosts<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    use serde::de::Error;
    let hosts = Vec::<String>::deserialize(deserializer)?;
    for host in &hosts {
        check_host_name(host).map_err(|why| {
            D::Error::custom(format!(
                "[console] file_script_hosts holds {host:?}, not a bare host name: {why}"
            ))
        })?;
    }
    Ok(hosts)
}

/// A bare host name (console-api.md, Amendment D-318-1, part 4): ASCII; two
/// or more labels joined by dots; each label 1 to 63 of `a-z`, `0-9` and
/// `-`, not starting or ending with `-`; at most 253 in all; the last label
/// not all digits. Else why not.
pub(crate) fn check_host_name(host: &str) -> Result<(), String> {
    if host.is_empty() {
        return Err("it is empty".into());
    }
    if host.len() > 253 {
        return Err("it is longer than 253 characters".into());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err("it is a single label".into());
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err("each label is 1 to 63 characters".into());
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("a label holds only a-z, 0-9 and -".into());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("a label neither starts nor ends with -".into());
        }
    }
    if labels[labels.len() - 1].bytes().all(|b| b.is_ascii_digit()) {
        return Err("its last label is all digits, as an address's is".into());
    }
    Ok(())
}

pub(crate) use crate::values::constants::DEFAULT_WORKFLOW_DIFF_MAX_LINES;

fn workflow_diff_max_lines() -> usize {
    DEFAULT_WORKFLOW_DIFF_MAX_LINES
}

/// `[console] silent_minutes` when none is given.
pub(crate) const DEFAULT_SILENT_MINUTES: u32 = 120;

/// The bound on `[console] silent_minutes`.
pub(crate) const SILENT_MINUTES: std::ops::RangeInclusive<u32> = 10..=1440;

fn silent_minutes() -> u32 {
    DEFAULT_SILENT_MINUTES
}

fn stuck_minutes() -> u32 {
    DEFAULT_STUCK_MINUTES
}

fn session_days() -> u32 {
    7
}

/// An origin is a scheme, `http` or `https`, and a host with an optional
/// port: no path, query or user.
fn origin<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    use serde::de::Error;
    let text = String::deserialize(deserializer)?;
    match canonical_origin(&text) {
        Some(_) => Ok(Some(text)),
        None => Err(D::Error::custom(format!(
            "console origin {text:?} is not a scheme and host such as https://box.example.ts.net"
        ))),
    }
}

/// An origin as a browser writes it, and its `host[:port]` as a browser
/// sends it in `Host`: lower case, without the scheme's default port. `None`
/// when `text` is not `http` or `https`, a host name or bracketed IPv6
/// address, and an optional port from 1 to 65535.
pub(crate) fn canonical_origin(text: &str) -> Option<(String, String)> {
    let text = text.to_ascii_lowercase();
    let (scheme, authority) = text.split_once("://")?;
    let default = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (name, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            // A browser writes an IPv6 address in its shortest form.
            let (ip, after) = rest.split_once(']')?;
            let ip: std::net::Ipv6Addr = ip.parse().ok()?;
            (format!("[{ip}]"), after)
        }
        None => {
            let at = authority.find(':').unwrap_or(authority.len());
            let name = &authority[..at];
            // Dot-separated labels of letters, digits and inner hyphens.
            let label = |label: &str| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            };
            if !name.split('.').all(label) {
                return None;
            }
            (name.to_string(), &authority[at..])
        }
    };
    let host = match port {
        "" => name,
        _ => match port.strip_prefix(':')?.parse::<u16>().ok()? {
            0 => return None,
            port if port == default => name,
            port => format!("{name}:{port}"),
        },
    };
    Some((format!("{scheme}://{host}"), host))
}

/// The console has no sign-in yet, so it must not be reachable off the host.
fn loopback<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<std::net::SocketAddr, D::Error> {
    use serde::de::Error;
    let addr = std::net::SocketAddr::deserialize(deserializer)?;
    match addr.ip().is_loopback() {
        true => Ok(addr),
        false => Err(D::Error::custom(format!(
            "console listen address {addr} is not a loopback address; \
             the console has no sign-in yet, so it listens on loopback only"
        ))),
    }
}

/// `yardd`: where it listens, the host it runs passes on, how often it
/// looks for work and where it keeps backups.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The Unix socket `yardd` serves the CLI on.
    pub socket: PathBuf,
    /// The configured host `yardd` runs conductor passes on.
    pub host: String,
    /// Which of `[repos]` is yard's own, the one a deploy of yard reads;
    /// [`super::Config::own_repo`] answers with it (worker.md, section 9a).
    #[serde(default)]
    pub(crate) own_repo: Option<String>,
    /// How often the dispatcher looks for work, in seconds.
    #[serde(default = "default_tick_secs")]
    pub(crate) tick_secs: u64,
    /// How long after a pass ends in a wait, or an error, before it runs
    /// again, in seconds. A rate limit waits as long as GitHub asked.
    #[serde(default = "default_wait_secs")]
    pub(crate) wait_secs: u64,
    /// Where backups of the database are written.
    pub backup_dir: PathBuf,
    /// How often a backup is made, in seconds.
    #[serde(default = "default_backup_secs")]
    pub(crate) backup_secs: u64,
    /// How long after a failed backup the next is tried, in seconds.
    #[serde(default = "default_backup_retry_secs")]
    pub(crate) backup_retry_secs: u64,
    /// How many hourly backups are kept; the oldest beyond this are
    /// deleted. The newest copies taken before a migration are kept apart.
    #[serde(default = "default_backup_keep")]
    pub(crate) backup_keep: usize,
    /// Where a copy is pushed each night, in order: `<host>:<dir>` (rsync
    /// over SSH; a path with no `:` is a local directory) or
    /// `rclone:<remote>:<dir>`. Empty, nothing is pushed. The load refuses
    /// a path starting with `~`, local or after `<host>:`, since nothing
    /// expands it: over SSH a relative path is from the login's home.
    #[serde(default)]
    pub backup_push: Vec<String>,
    /// The `backup_push` destinations that also get every hourly copy, in
    /// `hourly/`. The load refuses one that is not in `backup_push`.
    #[serde(default)]
    pub(crate) backup_push_hourly: Vec<String>,
    /// How many nightly copies each destination's `daily/` keeps.
    #[serde(default = "default_backup_push_days")]
    pub(crate) backup_push_days: usize,
    /// How many Sunday copies each destination's `weekly/` keeps.
    #[serde(default = "default_backup_push_weeks")]
    pub(crate) backup_push_weeks: usize,
    /// How long one push may take, in seconds; past that it is stopped and
    /// counts as failed.
    #[serde(default = "default_backup_push_secs")]
    pub(crate) backup_push_secs: u64,
    /// Optional: the address `yardd` listens on for workers (`yard worker`).
    /// Absent, no listener runs and every host runs its jobs in `yardd`.
    #[serde(default)]
    pub(crate) worker_listen: Option<std::net::SocketAddr>,
    /// How long a worker's jobs may outlive its last heartbeat ack, in
    /// seconds: the lease `registered` gives it. At least 120, so a live
    /// connection, dropped after 45 s of silence, never outlasts it.
    #[serde(
        default = "default_worker_lease_secs",
        deserialize_with = "at_least_two_minutes"
    )]
    pub(crate) worker_lease_secs: u64,
    /// How long a host's worker may be gone before `yard status` shows the
    /// host as down and yardd logs an alert, in seconds.
    #[serde(default = "default_host_alert_secs")]
    pub host_alert_secs: u64,
    /// How long a host's worker may be gone before yardd moves the waiting
    /// threads of a role with a `hosts` list off it, in minutes
    /// (role-machines.md section 5). At least 1.
    #[serde(
        default = "default_role_move_after_minutes",
        deserialize_with = "at_least_one_minute"
    )]
    pub(crate) role_move_after_minutes: u64,
    /// How long a placed ticket waits for a lane on its host before `yardd`
    /// moves it to a host with a free one, in seconds (parks.md section 3,
    /// Moved after a lane wait). 0 turns the move off; otherwise 300 to
    /// 86400.
    #[serde(
        default = "default_lane_wait_move_secs",
        deserialize_with = "off_or_lane_wait"
    )]
    pub(crate) lane_wait_move_secs: u64,
    /// Whether the app is offered the pages on posts. Off, every reader gets
    /// a page's plain form alone (pages.md, "A page on a post").
    #[serde(default = "yes")]
    pub(crate) pages: bool,
    /// The longest a `yard deploy start` waits for the running jobs to end,
    /// in minutes; the jobs still running then are stopped by the install
    /// (worker.md section 9a).
    #[serde(default = "default_deploy_drain_minutes")]
    pub(crate) deploy_drain_minutes: u64,
    /// Optional: the group the socket is given, mode 0660, so its members
    /// reach it (identities.md section 3). Absent, the socket keeps
    /// `yardd`'s own group.
    #[serde(default)]
    pub(crate) socket_group: Option<String>,
}

fn yes() -> bool {
    true
}

fn default_worker_lease_secs() -> u64 {
    7200
}

fn default_host_alert_secs() -> u64 {
    3600
}

fn default_role_move_after_minutes() -> u64 {
    15
}

/// 0 would move a thread, and lose its conversation, on any dropped link.
fn at_least_one_minute<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom(
            "role_move_after_minutes must be at least 1",
        )),
        minutes => Ok(minutes),
    }
}

fn default_deploy_drain_minutes() -> u64 {
    45
}

fn default_lane_wait_move_secs() -> u64 {
    1800
}

/// The bound on `[service] lane_wait_move_secs`, besides 0.
pub(crate) const LANE_WAIT_MOVE_SECS: std::ops::RangeInclusive<u64> = 300..=86_400;

fn off_or_lane_wait<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        secs if secs == 0 || LANE_WAIT_MOVE_SECS.contains(&secs) => Ok(secs),
        secs => Err(D::Error::custom(format!(
            "lane_wait_move_secs is 0 (off) or 300 to 86400; it is {secs}"
        ))),
    }
}

fn at_least_two_minutes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        secs if secs < 120 => Err(D::Error::custom(format!(
            "worker_lease_secs must be at least 120; it is {secs}"
        ))),
        secs => Ok(secs),
    }
}

fn default_tick_secs() -> u64 {
    30
}

fn default_wait_secs() -> u64 {
    60
}

fn default_backup_secs() -> u64 {
    60 * 60
}

fn default_backup_retry_secs() -> u64 {
    300
}

fn default_backup_keep() -> usize {
    6
}

fn default_backup_push_days() -> usize {
    7
}

fn default_backup_push_weeks() -> usize {
    4
}

fn default_backup_push_secs() -> u64 {
    1800
}
