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
//! The payload is the role, the title, the thread's id and the id of a
//! question inside it, and nothing else,
//! encrypted to the device's key (RFC 8291) by `web-push-native`. The Yard
//! app is sent through Apple's push service instead, with fixed words in
//! place of the title ([`apns`]); for a record to confirm it is also given
//! the record's name, so a press opens its card. An app device with a key is
//! also sealed the title, the thread's title and the start of the message
//! ([`text`]).

pub(crate) mod apns;
#[cfg(feature = "app-live-tests")]
pub(crate) mod app_live;
mod h2;
pub(crate) mod text;

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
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
pub(crate) const TEST_TITLE: &str = "Test notification";
/// The role a test notification names.
pub(crate) const TEST_ROLE: &str = "yard";
/// A thread's title is cut to this many bytes.
pub(crate) const TITLE_MAX_BYTES: usize = 120;
/// At most one notification per thread in this long.
pub(crate) const ONE_PER_THREAD: Duration = Duration::from_secs(60);
/// A device whose console was in view this recently is sent nothing.
pub(crate) const IN_VIEW: Duration = Duration::from_secs(15);
/// The longest one request to a push service may take.
pub(crate) const SEND_LIMIT: Duration = Duration::from_secs(10);
/// How long a push service keeps a notification for a device that is
/// offline.
pub(crate) const OTHER_TTL: Duration = Duration::from_secs(4 * 60 * 60);
/// When a failed send is tried again, after each failure: three retries
/// over five minutes.
pub(crate) const RETRY_AFTER: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(90),
    Duration::from_secs(180),
];
/// How long a 429 waits when it names no time.
const RETRY_AFTER_DEFAULT: Duration = Duration::from_secs(60);
/// How long the signature on a send is good for (RFC 8292 caps it at 24 hours).
const SIGNATURE_LIFE: Duration = Duration::from_secs(12 * 60 * 60);
/// The longest label a device may carry, in characters (D-288-1).
pub(crate) const LABEL_MAX_CHARS: usize = 40;
/// The longest endpoint taken, in bytes.
const ENDPOINT_MAX_BYTES: usize = 2048;

/// The key file: `keys/push.key` in the database's directory, outside the
/// database and outside the `files/` a backup copies.
pub(crate) fn key_path(config: &Config) -> PathBuf {
    config
        .database
        .parent()
        .unwrap_or(Path::new("."))
        .join("keys")
        .join("push.key")
}

/// The key pair that signs every send. Its `Debug` shows the public half
/// only.
pub(crate) struct PushKey {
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
    pub(crate) fn open(path: &Path) -> std::io::Result<PushKey> {
        let _lock = Self::lock(path)?;
        match std::fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => PushKey::from_file(path, &bytes),
            Ok(_) => {
                std::fs::remove_file(path)?;
                Self::create(path)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::create(path),
            Err(error) => Err(error),
        }
    }

    /// All key writers share an advisory lock, released even on process death.
    fn lock(path: &Path) -> std::io::Result<std::fs::File> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path.with_extension("key.lock"))?;
        // SAFETY: the file descriptor stays open for this call and the lock's lifetime.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(file)
    }

    /// Publish a fully synced temporary key by rename. The lock keeps every
    /// writer out between the existence check and rename; never overwrite a key.
    fn create(path: &Path) -> std::io::Result<PushKey> {
        let staged = path.with_extension("key.new");
        match std::fs::remove_file(&staged) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let key = Self::write(&staged, path)?;
        if path.try_exists()? {
            std::fs::remove_file(&staged)?;
            return Self::from_file(path, &std::fs::read(path)?);
        }
        std::fs::rename(&staged, path)?;
        if let Some(dir) = path.parent() {
            std::fs::File::open(dir)?.sync_all()?;
        }
        Ok(key)
    }

    /// A new pair in the file at `path`, replacing the one there.
    pub(crate) fn rotate(path: &Path) -> std::io::Result<PushKey> {
        let _lock = Self::lock(path)?;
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
    pub(crate) fn public(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.public_bytes())
    }

    fn public_bytes(&self) -> Vec<u8> {
        self.pair.public_key().public_key().to_bytes_uncompressed()
    }

    /// The SHA-256 of the raw public half: its first 16 hex digits in four
    /// groups of 4, separated by spaces (D-288-1). The one form System
    /// shows and `yardd` logs, so a new pair is seen.
    pub(crate) fn fingerprint(&self) -> String {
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
    pub(crate) fn made_at(&self) -> Timestamp {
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
pub(crate) fn binding(config: &Config, key: &PushKey) -> String {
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
pub(crate) fn end_stale(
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
pub(crate) fn rotate(config: &Config, store: &Store, by: &str) -> Result<usize, String> {
    store
        .atomically(|| {
            PushKey::rotate(&key_path(config))
                .map_err(|error| StoreError::Board(format!("the push key: {error}")))?;
            end_stale(config, store, by, "rotate").map(|(_, removed)| removed)
        })
        .map_err(|error| error.to_string())
}

/// Why a notification is sent: which switch holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Why {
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Notice {
    pub(crate) why: Why,
    pub(crate) role: String,
    pub(crate) title: String,
    pub(crate) thread: Option<i64>,
    /// The question inside `thread` this is about: the app opens a press of
    /// it on that card, and it replaces no notification but its own.
    #[serde(default)]
    pub(crate) question: Option<i64>,
    /// The name of the pending record this asks the owner to confirm: the
    /// app opens a press of it on that card.
    pub(crate) confirm: Option<String>,
    /// The thread's title as plain words, for the app; none outside a thread.
    pub(crate) subtitle: Option<String>,
    /// The start of the message ([`text`]), for the app: empty when the post
    /// holds nothing to say, none for the test. Never in the clear.
    pub(crate) text: Option<String>,
}

impl Notice {
    /// What "Send a test" sends (D-287-1).
    pub(crate) fn test() -> Notice {
        Notice {
            why: Why::Test,
            role: TEST_ROLE.to_string(),
            title: TEST_TITLE.to_string(),
            thread: None,
            question: None,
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
            question: None,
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

    /// What on a device it replaces: the earlier notification of the same
    /// question, or of the same thread.
    pub(crate) fn replaces(&self) -> Option<String> {
        match (self.question, self.thread) {
            (Some(question), _) => Some(format!("question-{question}")),
            (None, Some(thread)) => Some(format!("thread-{thread}")),
            (None, None) => None,
        }
    }

    /// The bytes encrypted to a browser: the role, the title, the
    /// thread's id and the question's, and nothing else.
    pub(crate) fn payload(&self) -> Vec<u8> {
        let mut payload = json!({ "role": self.role, "title": self.title, "thread": self.thread });
        if let Some(question) = self.question {
            payload["question"] = json!(question);
        }
        payload.to_string().into_bytes()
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
pub(crate) fn notice_for(store: &Store, post: &Post) -> Result<Option<Notice>, StoreError> {
    let Some(mut notice) = named(store, notice_by_id(store, post)?)? else {
        return Ok(None);
    };
    let files = store.post_files(&[post.id])?;
    let files = files.get(&post.id).map_or(&[][..], Vec::as_slice);
    let page = store.page_texts(&[post.id])?.remove(&post.id);
    notice.text = Some(text::of(post, files, page.as_deref()));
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
    let title = topic.shown_title();
    let thread_title = title;
    // A question inside a thread is its own item in Needs you.
    let inside = topic
        .owed(OWNER)
        .any(|owed| owed.id == post.id && owed.id != root);
    let title = if reminder {
        post.body.clone()
    } else if inside {
        post.headline()
    } else {
        thread_title.clone()
    };
    let why = if reminder || (post.kind == PostKind::Alert && to_owner) {
        Why::Alert
    } else if summary
        || topic.owed(OWNER).any(|owed| owed.id == post.id)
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
    let mut notice = Notice::in_thread(why, &post.sender, &title, Some(root)).under(&thread_title);
    notice.question = inside.then_some(post.id);
    Ok(Some(notice))
}

/// Check a subscription's endpoint: `https`, on port 443, with no user
/// part, its host exactly one of `hosts`. Returns it as a request target.
pub(crate) fn check_endpoint(endpoint: &str, hosts: &[String]) -> Result<ureq::http::Uri, String> {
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
pub(crate) fn device_keys(p256dh: &str, auth: &str) -> Result<(p256::PublicKey, [u8; 16]), String> {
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
pub(crate) fn request(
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
    if let Some(replaces) = notice.replaces() {
        headers.insert("Topic", replaces.parse().map_err(|_| "invalid push topic")?);
    }
    Ok(request)
}

/// A push service's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    /// `Retry-After`, in seconds, when the answer gave one.
    pub(crate) retry_after: Option<Duration>,
}

/// A `Retry-After` value (RFC 9110, 10.2.3) as a wait from `now`: whole
/// seconds, or an HTTP date in the form a sender must use, `Sun, 06 Nov 1994
/// 08:49:37 GMT`; a date already past is no wait. `None` for anything else.
pub(crate) fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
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
pub(crate) trait Transport: Send + Sync {
    /// Send `request`; `Err` when no answer came, within the limit or at all.
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String>;
}

/// The transport `yardd` uses: one request, no redirect followed, ended at
/// its limit.
pub(crate) struct Live {
    agent: ureq::Agent,
    limit: Duration,
}

impl Live {
    pub(crate) fn new(limit: Duration) -> Live {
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
pub(crate) struct Hub {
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
    pub(crate) fn seen(&self, device: i64, at: Duration) {
        self.lock().visible.insert(device, at);
    }

    /// Whether device `device`'s console was in view in the last
    /// [`IN_VIEW`] before `now`.
    pub(crate) fn in_view(&self, device: i64, now: Duration) -> bool {
        self.lock()
            .visible
            .get(&device)
            .is_some_and(|at| now.saturating_sub(*at) < IN_VIEW)
    }

    /// "Send a test" was pressed.
    pub(crate) fn ask_test(&self) {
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

mod sender;
pub(crate) use sender::Pusher;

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
        let title = topic.shown_title();
        notice = notice.under(&title);
    }
    let asked = text::plain(answer.record.asked.as_deref().unwrap_or(""));
    notice.text = Some(text::cut_words(&asked, text::TEXT_MAX_BYTES));
    notice.confirm = Some(answer.decision.name());
    Ok(Some(notice))
}

#[cfg(test)]
mod tests;
