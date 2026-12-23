//! Notifications to the owner's devices by Web Push (docs/design/console-api.md,
//! Amendment 2026-12-05 (9), and D-287-1).
//!
//! - [`PushKey`]: the key pair that signs each send (RFC 8292), a 0600 file
//!   in the key directory beside the database, never a row. Its private half
//!   is never printed, exported or sent.
//! - [`notice_for`]: what a new post sends, by the rules: an alert to the
//!   owner or to all, a post that puts its thread in Needs you or tags the
//!   owner, and, with
//!   the fourth switch on, any other post in a thread the owner is
//!   subscribed to. Never a post the owner wrote, an `event` line or
//!   anything in a thread the owner is not subscribed to.
//! - [`Pusher`]: the thread that finds what to send and sends it, each
//!   request held to [`SEND_LIMIT`], so a push service that never answers
//!   delays no post and no read.
//!
//! The payload is the role, the title and the thread's id, and nothing else,
//! encrypted to the device's key (RFC 8291) by `web-push-native`. The Yard
//! app is sent through Apple's push service instead, with fixed words in
//! place of the title ([`apns`]); for a record to confirm it is also given
//! the record's name, so a press opens its card. An app device with a key is
//! also sealed the title, the thread's title and the start of the message
//! ([`text`]).

pub mod apns;
mod h2;
pub mod text;

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{WebPushBuilder, p256};

use crate::config::Config;
use crate::ports::clock::Clock;
use crate::store::alerts::STILL_FAILING;
use crate::store::{
    OWNER, Post, PostKind, PushDevice, PushSwitches, SessionAnswer, Store, StoreError, YARDD,
    days_from_civil,
};
use crate::types::Timestamp;

/// The title of the notification "Send a test" sends (D-287-1).
pub const TEST_TITLE: &str = "Test notification";
/// The role a test notification names.
pub const TEST_ROLE: &str = "yard";
/// A thread's title is cut to this many bytes.
pub const TITLE_MAX_BYTES: usize = 120;
/// At most one notification per thread in this long.
pub const ONE_PER_THREAD: Duration = Duration::from_secs(60);
/// A device whose console was in view this recently is sent nothing.
pub const IN_VIEW: Duration = Duration::from_secs(15);
/// The longest one request to a push service may take.
pub const SEND_LIMIT: Duration = Duration::from_secs(10);
/// How long a push service keeps a notification for a device that is
/// offline.
pub const OTHER_TTL: Duration = Duration::from_secs(4 * 60 * 60);
/// When a failed send is tried again, after each failure: three retries
/// over five minutes.
pub const RETRY_AFTER: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(90),
    Duration::from_secs(180),
];
/// How long a 429 waits when it names no time.
const RETRY_AFTER_DEFAULT: Duration = Duration::from_secs(60);
/// How long the signature on a send is good for (RFC 8292 caps it at 24 hours).
const SIGNATURE_LIFE: Duration = Duration::from_secs(12 * 60 * 60);
/// The longest label a device may carry, in characters (D-288-1).
pub const LABEL_MAX_CHARS: usize = 40;
/// The longest endpoint taken, in bytes.
const ENDPOINT_MAX_BYTES: usize = 2048;

/// The key file: `keys/push.key` in the database's directory, outside the
/// database and outside the `files/` a backup copies.
pub fn key_path(config: &Config) -> PathBuf {
    config
        .database
        .parent()
        .unwrap_or(Path::new("."))
        .join("keys")
        .join("push.key")
}

/// The key pair that signs every send. Its `Debug` shows the public half
/// only.
pub struct PushKey {
    pair: ES256KeyPair,
    made_at: Timestamp,
}

impl std::fmt::Debug for PushKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushKey")
            .field("public", &self.public())
            .field("made_at", &self.made_at)
            .finish()
    }
}

impl PushKey {
    /// The key in the file at `path`, made there first when there is none.
    pub fn open(path: &Path) -> std::io::Result<PushKey> {
        match std::fs::read(path) {
            Ok(bytes) => PushKey::from_file(path, &bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match PushKey::write(path, path) {
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        PushKey::from_file(path, &std::fs::read(path)?)
                    }
                    made => made,
                }
            }
            Err(error) => Err(error),
        }
    }

    /// A new pair in the file at `path`, replacing the one there.
    pub fn rotate(path: &Path) -> std::io::Result<PushKey> {
        let staged = path.with_extension("key.new");
        let _ = std::fs::remove_file(&staged);
        let key = PushKey::write(&staged, path)?;
        std::fs::rename(&staged, path)?;
        Ok(key)
    }

    /// Make a pair and write its private half to `at`, a new file of mode
    /// 0600 in a directory of mode 0700, to be read as `path`.
    fn write(at: &Path, path: &Path) -> std::io::Result<PushKey> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = at.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let pair = ES256KeyPair::generate();
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(at)?;
        file.write_all(&pair.to_bytes())?;
        file.sync_all()?;
        drop(file);
        Ok(PushKey {
            pair,
            made_at: made_at(at).or_else(|_| made_at(path))?,
        })
    }

    fn from_file(path: &Path, bytes: &[u8]) -> std::io::Result<PushKey> {
        let pair = ES256KeyPair::from_bytes(bytes).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} does not hold a push key", path.display()),
            )
        })?;
        Ok(PushKey {
            pair,
            made_at: made_at(path)?,
        })
    }

    /// The public half, uncompressed and base64url: the console's
    /// `applicationServerKey`.
    pub fn public(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.public_bytes())
    }

    fn public_bytes(&self) -> Vec<u8> {
        self.pair.public_key().public_key().to_bytes_uncompressed()
    }

    /// The SHA-256 of the raw public half: its first 16 hex digits in four
    /// groups of 4, separated by spaces (D-288-1). The one form System
    /// shows and `yardd` logs, so a new pair is seen.
    pub fn fingerprint(&self) -> String {
        let hex: String = self
            .digest()
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        [&hex[0..4], &hex[4..8], &hex[8..12], &hex[12..16]].join(" ")
    }

    fn digest(&self) -> Vec<u8> {
        ring::digest::digest(&ring::digest::SHA256, &self.public_bytes())
            .as_ref()
            .to_vec()
    }

    /// What a subscription is bound to: the first 16 bytes of the same
    /// digest in hex pairs. It is kept as ticket 36 stored it, so a device
    /// subscribed before the shown form changed stays subscribed.
    fn binding_id(&self) -> String {
        self.digest()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    /// When the pair was made: its file's time.
    pub fn made_at(&self) -> Timestamp {
        self.made_at
    }
}

fn made_at(path: &Path) -> std::io::Result<Timestamp> {
    let modified = std::fs::metadata(path)?.modified()?;
    let ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    Ok(Timestamp(ms))
}

/// What a subscription is made under: the key pair's fingerprint and the
/// console's origin. A change to either ends every subscription made under
/// the old one (console-api.md, Amendment 2026-12-05 (9)).
pub fn binding(config: &Config, key: &PushKey) -> String {
    let origin =
        config
            .console
            .as_ref()
            .map_or_else(String::new, |console| match &console.origin {
                Some(origin) => crate::config::canonical_origin(origin)
                    .map_or_else(|| origin.clone(), |(origin, _)| origin),
                None => format!("http://{}", console.listen),
            });
    format!("{}@{origin}", key.binding_id())
}

/// Read the key file and end every subscription not made under it and this
/// console's origin, in one write transaction. The key is read after the
/// write lock is held, so a rotation or a subscription made meanwhile is
/// never judged against an older key. Returns the key and how many devices
/// were removed.
pub fn end_stale(
    config: &Config,
    store: &Store,
    by: &str,
    why: &str,
) -> Result<(PushKey, usize), StoreError> {
    store.joined(|| {
        let key = PushKey::open(&key_path(config))
            .map_err(|error| StoreError::Board(format!("the push key: {error}")))?;
        let removed = store.remove_push_devices_not_bound_to(&binding(config, &key), by, why)?;
        Ok((key, removed))
    })
}

/// `yard push rotate`: a new pair, and every subscription made with the old
/// one removed. The new file is put in place and the old subscriptions are
/// removed inside one write transaction, so a subscription cannot be made
/// between the two and then lost. A stop or a failed write in between rolls
/// the removal back and leaves old subscriptions that [`end_stale`] removes
/// at the next start. Returns how many devices were removed.
pub fn rotate(config: &Config, store: &Store, by: &str) -> Result<usize, String> {
    store
        .atomically(|| {
            PushKey::rotate(&key_path(config))
                .map_err(|error| StoreError::Board(format!("the push key: {error}")))?;
            end_stale(config, store, by, "rotate").map(|(_, removed)| removed)
        })
        .map_err(|error| error.to_string())
}

/// Why a notification is sent: which switch holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A thread entered Needs you, or a record waits to be confirmed.
    NeedsYou,
    /// An alert to the owner or to all.
    Alert,
    /// Any other post in a thread the owner is in.
    Reply,
    /// "Send a test": every device, past every rule.
    Test,
}

/// One notification: what it says and how long it is worth delivering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub why: Why,
    pub role: String,
    pub title: String,
    pub thread: Option<i64>,
    /// The name of the pending record this asks the owner to confirm: the
    /// app opens a press of it on that card.
    pub confirm: Option<String>,
    /// The thread's title as plain words, for the app; none outside a thread.
    pub subtitle: Option<String>,
    /// The start of the message ([`text`]), for the app: empty when the post
    /// holds nothing to say, none for the test. Never in the clear.
    pub text: Option<String>,
}

impl Notice {
    /// What "Send a test" sends (D-287-1).
    pub fn test() -> Notice {
        Notice {
            why: Why::Test,
            role: TEST_ROLE.to_string(),
            title: TEST_TITLE.to_string(),
            thread: None,
            confirm: None,
            subtitle: None,
            text: None,
        }
    }

    fn in_thread(why: Why, role: &str, title: &str, thread: Option<i64>) -> Notice {
        Notice {
            why,
            role: role.to_string(),
            title: cut(title, TITLE_MAX_BYTES).to_string(),
            thread,
            confirm: None,
            subtitle: None,
            text: None,
        }
    }

    /// The thread's title, `title`, as the app shows it under the role.
    fn under(mut self, title: &str) -> Notice {
        let title = text::plain(title);
        self.subtitle = Some(cut(&title, TITLE_MAX_BYTES).to_string()).filter(|t| !t.is_empty());
        self
    }

    /// The bytes encrypted to a browser: the role, the title and the
    /// thread's id, and nothing else.
    pub fn payload(&self) -> Vec<u8> {
        json!({ "role": self.role, "title": self.title, "thread": self.thread })
            .to_string()
            .into_bytes()
    }

    fn switched_on(&self, switches: PushSwitches) -> bool {
        match self.why {
            Why::NeedsYou => switches.needs_you,
            Why::Alert => switches.alerts,
            Why::Reply => switches.replies,
            Why::Test => true,
        }
    }
}

/// `text` cut to at most `max` bytes, at a character's edge.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What post `post` sends, by the rules, before the switches; `None` when
/// it sends nothing.
pub fn notice_for(store: &Store, post: &Post) -> Result<Option<Notice>, StoreError> {
    let Some(mut notice) = named(store, notice_by_id(store, post)?)? else {
        return Ok(None);
    };
    let files = store.post_files(&[post.id])?;
    let files = files.get(&post.id).map_or(&[][..], Vec::as_slice);
    notice.text = Some(text::of(post, files));
    Ok(Some(notice))
}

/// `notice` with its sender called by its label (console-api.md, "Display
/// names").
fn named(store: &Store, notice: Option<Notice>) -> Result<Option<Notice>, StoreError> {
    let Some(mut notice) = notice else {
        return Ok(None);
    };
    notice.role = store.labels()?.label(&notice.role).to_string();
    Ok(Some(notice))
}

/// `title`, of the topic of root `root`, as a notification says it: a
/// standing topic's title is its role's id, so say the role's label.
fn labelled_title(store: &Store, root: i64, title: String) -> Result<String, StoreError> {
    Ok(match store.standing_role(root)? {
        Some(role) if title == role => store.labels()?.label(&role).to_string(),
        _ => title,
    })
}

fn notice_by_id(store: &Store, post: &Post) -> Result<Option<Notice>, StoreError> {
    // The one `event` that sends: a role still failing after an hour.
    let reminder = post.kind == PostKind::Event
        && post.sender == YARDD
        && post.body.starts_with(STILL_FAILING);
    if post.sender == OWNER || post.turn || (post.kind == PostKind::Event && !reminder) {
        return Ok(None);
    }
    let to_owner = post.addressee == OWNER || post.addressee == "all";
    let topic = match store.topic(post.id) {
        Ok(topic) => topic,
        // An alert to all is a post in no thread: it is sent with its
        // headline and no thread. Any other post in no thread is not the
        // owner's.
        Err(StoreError::NotInTopic(_)) if post.kind == PostKind::Alert && to_owner => {
            let title = post.headline();
            let title = title.as_str();
            return Ok(Some(Notice::in_thread(
                Why::Alert,
                &post.sender,
                title,
                None,
            )));
        }
        // A park the owner takes enters Needs you with no thread
        // (console-api.md, "A stop's notice").
        Err(StoreError::NotInTopic(_))
            if post.kind == PostKind::Park && post.addressee == OWNER =>
        {
            let title = post.headline();
            return Ok(Some(Notice::in_thread(
                Why::NeedsYou,
                &post.sender,
                &title,
                None,
            )));
        }
        Err(StoreError::NotInTopic(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let root = topic.root.id;
    // A post reaches the owner only in a thread the owner is subscribed to
    // (console-api.md, The board, Who gets a post).
    if !topic.is_subscribed(OWNER) {
        return Ok(None);
    }
    // A stand-up's reports and the roles' discussion send nothing; its
    // summary does, after the close too (D-1503-1).
    let standup = store.standup_state(root)?;
    if standup.is_some_and(|state| !state.for_owner(&topic, post)) {
        return Ok(None);
    }
    let summary = standup.is_some_and(|state| state.summary == Some(post.id));
    // A standing topic is titled by its role (t-1257). A post in a thread
    // inside one is sent with that thread's headline and opens it.
    let (title, root) = match store.dm_thread(post.id)? {
        Some(thread) if thread.root.id != post.id => {
            (thread.shown_root().headline(), thread.root.id)
        }
        _ => (labelled_title(store, root, topic.shown_title())?, root),
    };
    let thread_title = title;
    let title = if reminder {
        post.body.clone()
    } else {
        thread_title.clone()
    };
    let why = if reminder || (post.kind == PostKind::Alert && to_owner) {
        Why::Alert
    } else if summary
        || topic.needs(OWNER).is_some_and(|needs| needs.id == post.id)
        || (post.tags.iter().any(|tag| tag == OWNER)
            && topic
                .waiting_on(OWNER)
                .is_some_and(|first| first.id == post.id))
    {
        // A thread entering Needs you, or a post tagging the owner
        // (console-api.md, Notifications, What is sent): the first since
        // the owner last wrote there, so a second tag sends nothing new.
        Why::NeedsYou
    } else {
        Why::Reply
    };
    Ok(Some(
        Notice::in_thread(why, &post.sender, &title, Some(root)).under(&thread_title),
    ))
}

/// Check a subscription's endpoint: `https`, on port 443, with no user
/// part, its host exactly one of `hosts`. Returns it as a request target.
pub fn check_endpoint(endpoint: &str, hosts: &[String]) -> Result<ureq::http::Uri, String> {
    if endpoint.len() > ENDPOINT_MAX_BYTES {
        return Err(format!("the endpoint is over {ENDPOINT_MAX_BYTES} bytes"));
    }
    let url = url::Url::parse(endpoint).map_err(|_| "the endpoint is not a URL".to_string())?;
    if url.scheme() != "https" {
        return Err("the endpoint is not https".into());
    }
    if url.port_or_known_default() != Some(443) {
        return Err("the endpoint is not on port 443".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the endpoint carries a user".into());
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return Err("the endpoint's host is not a name".into());
    };
    if !hosts.iter().any(|listed| listed == host) {
        return Err(format!("{host} is not one of [console] push_hosts"));
    }
    url.as_str()
        .parse()
        .map_err(|_| "the endpoint is not a URL".to_string())
}

/// A device's keys as the browser gave them: `p256dh`, a P-256 public key,
/// and `auth`, 16 bytes, each base64url.
pub fn device_keys(p256dh: &str, auth: &str) -> Result<(p256::PublicKey, [u8; 16]), String> {
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text.trim_end_matches('='));
    let public = decode(p256dh)
        .ok()
        .and_then(|bytes| p256::PublicKey::from_sec1_bytes(&bytes).ok())
        .ok_or("keys.p256dh is not a P-256 public key in base64url")?;
    let auth: [u8; 16] = decode(auth)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("keys.auth is not 16 bytes in base64url")?;
    Ok((public, auth))
}

/// The encrypted, signed request that carries `notice` to `device`.
pub fn request(
    key: &PushKey,
    contact: &str,
    hosts: &[String],
    device: &PushDevice,
    notice: &Notice,
    ttl: u64,
) -> Result<ureq::http::Request<Vec<u8>>, String> {
    let endpoint = check_endpoint(&device.endpoint, hosts)?;
    let (public, auth) = device_keys(&device.p256dh, &device.auth)?;
    let mut request = WebPushBuilder::new(endpoint, public, auth)
        .with_valid_duration(SIGNATURE_LIFE)
        .with_vapid(&key.pair, contact)
        .build(notice.payload())
        .map_err(|error| format!("building the push: {error}"))?;
    let headers = request.headers_mut();
    headers.insert("TTL", ttl.into());
    headers.insert("Urgency", ureq::http::HeaderValue::from_static("normal"));
    Ok(request)
}

/// A push service's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    /// `Retry-After`, in seconds, when the answer gave one.
    pub retry_after: Option<Duration>,
}

/// A `Retry-After` value (RFC 9110, 10.2.3) as a wait from `now`: whole
/// seconds, or an HTTP date in the form a sender must use, `Sun, 06 Nov 1994
/// 08:49:37 GMT`; a date already past is no wait. `None` for anything else.
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse().ok().map(Duration::from_secs);
    }
    let parts: Vec<&str> = value.split_ascii_whitespace().collect();
    let [weekday, day, month, year, time, "GMT"] = parts[..] else {
        return None;
    };
    if !weekday.ends_with(',') {
        return None;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| *name == month)? as i64
        + 1;
    let clock: Vec<i64> = time
        .split(':')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let [hour, minute, second] = clock[..] else {
        return None;
    };
    let (day, year): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let at = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    let now = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    Some(Duration::from_secs(u64::try_from(at - now).unwrap_or(0)))
}

/// A request to a push service.
type PushRequest = ureq::http::Request<Vec<u8>>;

/// How a request reaches a push service.
pub trait Transport: Send + Sync {
    /// Send `request`; `Err` when no answer came, within the limit or at all.
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String>;
}

/// The transport `yardd` uses: one request, no redirect followed, ended at
/// its limit.
pub struct Live {
    agent: ureq::Agent,
    limit: Duration,
}

impl Live {
    pub fn new(limit: Duration) -> Live {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(limit))
            .user_agent("yard")
            .build()
            .into();
        Live { agent, limit }
    }
}

impl Transport for Live {
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String> {
        // Apple's push service, for the app, takes HTTP/2 alone.
        if request.version() == ureq::http::Version::HTTP_2 {
            return h2::send(request, self.limit);
        }
        let response = self.agent.run(request).map_err(|error| error.to_string())?;
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| parse_retry_after(value, SystemTime::now()));
        Ok(Answer {
            status: response.status().as_u16(),
            retry_after,
        })
    }
}

/// What the console tells the sender: which device's console is in view,
/// and the tests asked for.
#[derive(Default)]
pub struct Hub {
    inner: Mutex<HubState>,
}

#[derive(Default)]
struct HubState {
    /// Each device's last poll in view, on the monotonic clock.
    visible: HashMap<i64, Duration>,
    tests: usize,
}

impl Hub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Device `device`'s console polled while in view, at `at`.
    pub fn seen(&self, device: i64, at: Duration) {
        self.lock().visible.insert(device, at);
    }

    /// Whether device `device`'s console was in view in the last
    /// [`IN_VIEW`] before `now`.
    pub fn in_view(&self, device: i64, now: Duration) -> bool {
        self.lock()
            .visible
            .get(&device)
            .is_some_and(|at| now.saturating_sub(*at) < IN_VIEW)
    }

    /// "Send a test" was pressed.
    pub fn ask_test(&self) {
        self.lock().tests += 1;
    }

    /// Take one test asked for; false when none is waiting.
    fn take_test(&self) -> bool {
        let mut state = self.lock();
        let waiting = state.tests > 0;
        state.tests = state.tests.saturating_sub(1);
        waiting
    }
}

/// A send to try again.
struct Retry {
    device: i64,
    notice: Notice,
    /// How many tries have failed.
    failed: usize,
    due: Duration,
}

/// The thread that sends notifications.
pub struct Pusher {
    /// The config as of the last tick: taken again from `live`, when there
    /// is one, at the start of each tick.
    pub config: Config,
    live: Option<crate::config::Live>,
    pub clock: Arc<dyn Clock>,
    pub hub: Arc<Hub>,
    pub transport: Arc<dyn Transport>,
    /// The newest post already handled.
    seen_post: i64,
    /// The records to confirm already handled, by row, while each is still
    /// to confirm. Rows, not a high-water mark: `pending_answers` is in
    /// the order the owner said them, which is not the order written.
    seen_records: HashSet<i64>,
    /// When each thread was last sent a notification.
    last_per_thread: HashMap<i64, Duration>,
    retries: Vec<Retry>,
    /// The signed token sends to the app carry.
    tokens: apns::Tokens,
    /// Why push to the app was last found off, logged once per change.
    apns_off: Option<String>,
}

/// How often the sender looks for what to send.
const EVERY: Duration = Duration::from_secs(1);

impl Pusher {
    /// A sender that sends only for what is written after `store`'s
    /// present. It first ends each subscription not made under the current
    /// key pair and console origin.
    pub fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        hub: Arc<Hub>,
        transport: Arc<dyn Transport>,
        store: &Store,
    ) -> Result<Pusher, StoreError> {
        let pusher = Pusher {
            config,
            live: None,
            clock,
            hub,
            transport,
            seen_post: store.last_post_id()?,
            seen_records: store
                .pending_answers()?
                .iter()
                .map(|answer| answer.record.row)
                .collect(),
            last_per_thread: HashMap::new(),
            retries: Vec::new(),
            tokens: apns::Tokens::default(),
            apns_off: None,
        };
        // A key that cannot be read is no reason not to start: each send
        // reports it.
        if pusher.config.console.is_some()
            && let Err(error) = pusher.key(store)
        {
            eprintln!("yardd: notifications: {error}");
        }
        Ok(pusher)
    }

    /// A sender that follows `live`: each tick uses the config in force
    /// then, so a reload's contact, hosts and origin reach the next
    /// notification.
    pub fn following(mut self, live: crate::config::Live) -> Pusher {
        self.live = Some(live);
        self
    }

    pub fn run(mut self) {
        loop {
            let done = Store::open_configured(&self.config, self.clock.clone())
                .and_then(|store| self.tick(&store));
            if let Err(error) = done {
                eprintln!("yardd: notifications: {error}");
            }
            std::thread::sleep(EVERY);
        }
    }

    /// Send what is due: the tests asked for, what the posts and records
    /// written since the last tick send, and the retries whose time came.
    /// A post or record counts as handled only once its notification is
    /// made, so an error leaves it for the next tick.
    pub fn tick(&mut self, store: &Store) -> Result<(), StoreError> {
        if let Some(live) = &self.live {
            self.config = (*live.get()).clone();
        }
        while self.hub.take_test() {
            if let Err(error) = self.notify(store, &Notice::test()) {
                self.hub.ask_test();
                return Err(error);
            }
        }
        for post in store.posts_after(self.seen_post)? {
            if let Some(notice) = notice_for(store, &post)? {
                self.notify(store, &notice)?;
            }
            self.seen_post = post.id;
        }
        let pending = store.pending_answers()?;
        self.seen_records
            .retain(|row| pending.iter().any(|answer| answer.record.row == *row));
        for answer in pending {
            if self.seen_records.contains(&answer.record.row) {
                continue;
            }
            if let Some(notice) = named(store, record_notice(store, &answer)?)? {
                self.notify(store, &notice)?;
            }
            self.seen_records.insert(answer.record.row);
        }
        self.send_due(store)
    }

    /// Send the retries whose time came. A retry stays queued until it is
    /// handled: an error, from the key or from one retry, puts that retry
    /// and every one not yet tried back for the next tick.
    fn send_due(&mut self, store: &Store) -> Result<(), StoreError> {
        let now = self.clock.monotonic();
        if !self.retries.iter().any(|retry| retry.due <= now) {
            return Ok(());
        }
        let key = self.key(store)?;
        let (due, later) = std::mem::take(&mut self.retries)
            .into_iter()
            .partition::<Vec<_>, _>(|retry| retry.due <= now);
        self.retries = later;
        let mut due = due.into_iter();
        while let Some(retry) = due.next() {
            if let Err(error) = self.retry(store, &key, &retry, now) {
                self.retries.push(retry);
                self.retries.extend(due);
                return Err(error);
            }
        }
        Ok(())
    }

    /// One due retry: to its device if it is still there and the rules do
    /// not hold it back now.
    fn retry(
        &mut self,
        store: &Store,
        key: &PushKey,
        retry: &Retry,
        now: Duration,
    ) -> Result<(), StoreError> {
        let Some(device) = store.push_device(retry.device)? else {
            return Ok(());
        };
        // The rules are asked again: the owner may have switched the kind
        // off, unsubscribed from the thread or opened the console.
        if self.held_back(store, &retry.notice, Some(device.id), now)? {
            return Ok(());
        }
        self.send(store, key, &device, &retry.notice, retry.failed)
    }

    /// Whether the rules hold `notice` back now: its switch is off, the
    /// owner is no longer subscribed to its thread, or, with `device`, that
    /// device's console is in view. A test is held back by none.
    fn held_back(
        &self,
        store: &Store,
        notice: &Notice,
        device: Option<i64>,
        now: Duration,
    ) -> Result<bool, StoreError> {
        if !notice.switched_on(store.push_switches()?) {
            return Ok(true);
        }
        // A thread inside a standing topic is a message of it, with no
        // subscribers of its own: the standing topic's are its (t-1257).
        if let (Some(thread), Why::NeedsYou | Why::Alert | Why::Reply) = (notice.thread, notice.why)
            && !store.is_subscribed(store.post(thread)?.topic.unwrap_or(thread), OWNER)?
        {
            return Ok(true);
        }
        Ok(notice.why != Why::Test && device.is_some_and(|id| self.hub.in_view(id, now)))
    }

    /// Send `notice` to each device the rules let it reach: the switches and
    /// subscription, then one per thread in a minute, then the devices not in view.
    /// A test passes every rule. The minute counts only a notification that
    /// is sent.
    pub fn notify(&mut self, store: &Store, notice: &Notice) -> Result<(), StoreError> {
        let now = self.clock.monotonic();
        if self.held_back(store, notice, None, now)? {
            return Ok(());
        }
        let limited = match (notice.thread, notice.why) {
            (Some(thread), Why::NeedsYou | Why::Alert | Why::Reply) => Some(thread),
            _ => None,
        };
        if let Some(thread) = limited
            && self
                .last_per_thread
                .get(&thread)
                .is_some_and(|at| now.saturating_sub(*at) < ONE_PER_THREAD)
        {
            return Ok(());
        }
        // A browser is sent to only with a contact; the app only while
        // every `apns_*` setting is set and its key loads.
        let contact = self
            .config
            .console
            .as_ref()
            .is_some_and(|console| console.push_contact.is_some());
        let app = store.push_devices()?.iter().any(|device| device.is_app())
            && self.apns_settings().is_some();
        if !contact && !app {
            return Ok(());
        }
        let key = self.key(store)?;
        let mut devices = Vec::new();
        for device in store.push_devices()? {
            let reached = if device.is_app() { app } else { contact };
            if reached && !self.held_back(store, notice, Some(device.id), now)? {
                devices.push(device);
            }
        }
        if devices.is_empty() {
            return Ok(());
        }
        for device in devices {
            self.send(store, &key, &device, notice, 0)?;
        }
        if let Some(thread) = limited {
            self.last_per_thread.insert(thread, now);
        }
        Ok(())
    }

    /// The app's settings and key, or `None` while push to the app is off.
    /// Why it is off is logged once each time it changes: the line names
    /// settings, never the key's path or contents.
    fn apns_settings(&mut self) -> Option<apns::Settings> {
        match apns::Settings::load(&self.config) {
            Ok(settings) => {
                self.apns_off = None;
                Some(settings)
            }
            Err(line) => {
                if self.apns_off.as_ref() != Some(&line) {
                    eprintln!("yardd: notifications: {line}");
                    self.apns_off = Some(line);
                }
                None
            }
        }
    }

    /// The request that carries `notice` to `device`: `Ok(None)` when it
    /// cannot go now (no contact for a browser, push to the app off), `Err`
    /// when the device itself is at fault.
    fn request_for(
        &mut self,
        store: &Store,
        key: &PushKey,
        device: &PushDevice,
        notice: &Notice,
        ttl: u64,
    ) -> Result<Result<Option<PushRequest>, String>, StoreError> {
        let Some(console) = self.config.console.clone() else {
            return Ok(Ok(None));
        };
        if !device.is_app() {
            let Some(contact) = &console.push_contact else {
                return Ok(Ok(None));
            };
            return Ok(request(key, contact, &console.push_hosts, device, notice, ttl).map(Some));
        }
        let Some(settings) = self.apns_settings() else {
            return Ok(Ok(None));
        };
        let badge = crate::service::console::topics::needs_you_count(store)?;
        let now = self.clock.now();
        let token = match self.tokens.token(&settings, now) {
            Ok(token) => token,
            Err(why) => return Ok(Err(why)),
        };
        let to = apns::To {
            device: &device.endpoint,
            id: device.id,
            environment: device.environment.as_deref().unwrap_or(""),
            key: device.device_key.as_deref(),
            origin: console.origin.as_deref(),
            hosts: &console.push_hosts,
            topic: &settings.topic,
            token: &token,
            badge,
            ttl,
            now,
        };
        Ok(apns::request(&to, notice).map(Some))
    }

    /// The key pair, made first when there is none, after ending each
    /// subscription not made under it and this console's origin.
    fn key(&self, store: &Store) -> Result<PushKey, StoreError> {
        let (key, ended) = end_stale(&self.config, store, YARDD, "key or origin changed")?;
        if ended > 0 {
            eprintln!(
                "yardd: notifications: {ended} subscription(s) ended: the key or origin changed \
                 (key {})",
                key.fingerprint()
            );
        }
        Ok(key)
    }

    /// One request to one device, after `failed` failed tries: a success
    /// stamps it, "gone" removes it, and another failure marks it failing
    /// and is tried again while tries are left.
    fn send(
        &mut self,
        store: &Store,
        key: &PushKey,
        device: &PushDevice,
        notice: &Notice,
        failed: usize,
    ) -> Result<(), StoreError> {
        let ttl = OTHER_TTL.as_secs();
        let request = match self.request_for(store, key, device, notice, ttl)? {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(why) => {
                eprintln!("yardd: notifications: device {}: {why}", device.id);
                return store.push_failed(device.id, None);
            }
        };
        let (status, wait) = match self.transport.send(request) {
            Ok(answer) if (200..300).contains(&answer.status) => {
                return store.push_sent(device.id);
            }
            Ok(Answer {
                status: 404 | 410, ..
            }) => {
                store.remove_push_device(device.id, YARDD, "gone")?;
                return Ok(());
            }
            Ok(Answer {
                status: 429,
                retry_after,
            }) => (Some(429), retry_after.unwrap_or(RETRY_AFTER_DEFAULT)),
            Ok(answer) => (Some(answer.status), RETRY_AFTER[failed.min(2)]),
            Err(why) => {
                eprintln!("yardd: notifications: device {}: {why}", device.id);
                (None, RETRY_AFTER[failed.min(2)])
            }
        };
        store.push_failed(device.id, status)?;
        if failed < RETRY_AFTER.len() {
            self.retries.push(Retry {
                device: device.id,
                notice: notice.clone(),
                failed: failed + 1,
                due: self.clock.monotonic() + wait,
            });
        }
        Ok(())
    }
}

/// What a record waiting to be confirmed sends: that its role needs the
/// owner to confirm an answer, with the question asked, on one line and cut
/// to fit. The owner's own words are not sent. It names the record, and the
/// thread when the record is in one.
fn record_notice(store: &Store, answer: &SessionAnswer) -> Result<Option<Notice>, StoreError> {
    let role = answer.decision.recorded_by.as_deref().unwrap_or(YARDD);
    let topic = match answer.decision.topic {
        Some(topic) => Some(store.topic(topic)?),
        None => None,
    };
    let thread = topic.as_ref().map(|topic| topic.root.id);
    let mut title = "Needs you to confirm an answer".to_string();
    if let Some(asked) = &answer.record.asked {
        let asked: Vec<&str> = asked.split_whitespace().collect();
        title = format!("{title}: {}", asked.join(" "));
    }
    let mut notice = Notice::in_thread(Why::NeedsYou, role, &title, thread);
    if let Some(topic) = &topic {
        let title = labelled_title(store, topic.root.id, topic.title())?;
        notice = notice.under(&title);
    }
    let asked = text::plain(answer.record.asked.as_deref().unwrap_or(""));
    notice.text = Some(text::cut_words(&asked, text::TEXT_MAX_BYTES));
    notice.confirm = Some(answer.decision.name());
    Ok(Some(notice))
}

#[cfg(test)]
mod tests;
