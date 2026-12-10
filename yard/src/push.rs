//! Notifications to the owner's devices by Web Push (docs/design/console-api.md,
//! Amendment 2026-12-05 (9), and D-287-1).
//!
//! - [`PushKey`]: the key pair that signs each send (RFC 8292), a 0600 file
//!   in the key directory beside the database, never a row. Its private half
//!   is never printed, exported or sent.
//! - [`notice_for`]: what a new post sends, by the rules: an alert to the
//!   owner or to all, a post that leaves the owner owing, and, with the
//!   fourth switch on, any other post in a thread the owner is in. Never a
//!   post the owner wrote, an `event` line or anything in a muted thread.
//! - [`Pusher`]: the thread that finds what to send and sends it, each
//!   request held to [`SEND_LIMIT`], so a push service that never answers
//!   delays no post and no read.
//!
//! The payload is the role, the title and the thread's id, and nothing else,
//! encrypted to the device's key (RFC 8291) by `web-push-native`.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{WebPushBuilder, p256};

use crate::config::Config;
use crate::ports::clock::Clock;
use crate::store::{OWNER, Post, PostKind, PushDevice, PushSwitches, Store, StoreError, YARDD};
use crate::types::Timestamp;

/// The body of a permission card's notification.
pub const PERMISSION_BODY: &str = "wants to run a command";
/// The title of the notification "Send a test" sends (D-287-1).
pub const TEST_TITLE: &str = "Test notification";
/// The role a test notification names.
pub const TEST_ROLE: &str = "yard";
/// A thread's title is cut to this many bytes.
pub const TITLE_MAX_BYTES: usize = 120;
/// At most one notification per thread in this long, a permission card
/// excepted.
pub const ONE_PER_THREAD: Duration = Duration::from_secs(60);
/// A device whose console was in view this recently is sent nothing.
pub const IN_VIEW: Duration = Duration::from_secs(15);
/// The longest one request to a push service may take.
pub const SEND_LIMIT: Duration = Duration::from_secs(10);
/// How long a push service keeps a notification that is not a permission
/// card for a device that is offline.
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
/// The longest label a device may carry, in bytes.
pub const LABEL_MAX_BYTES: usize = 60;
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

    /// The SHA-256 of the public half, its first 16 bytes in hex pairs, so
    /// a new pair is seen.
    pub fn fingerprint(&self) -> String {
        let digest = ring::digest::digest(&ring::digest::SHA256, &self.public_bytes());
        digest.as_ref()[..16]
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

/// `yard push rotate`: a new pair, and every subscription removed, since
/// each was made with the old one. Returns how many devices were removed.
pub fn rotate(config: &Config, store: &Store, by: &str) -> Result<usize, String> {
    PushKey::rotate(&key_path(config)).map_err(|error| format!("the push key: {error}"))?;
    store
        .remove_push_devices(by, "rotate")
        .map_err(|error| error.to_string())
}

/// Why a notification is sent: which switch holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A permission card started waiting.
    Permission,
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
    /// When a permission card expires; `None` for every other notice.
    pub expires_at: Option<Timestamp>,
}

impl Notice {
    /// A permission card started waiting in `thread`, until `expires_at`.
    /// The command is never in it.
    pub fn permission(role: &str, thread: i64, expires_at: Timestamp) -> Notice {
        Notice {
            why: Why::Permission,
            role: role.to_string(),
            title: PERMISSION_BODY.to_string(),
            thread: Some(thread),
            expires_at: Some(expires_at),
        }
    }

    /// What "Send a test" sends (D-287-1).
    pub fn test() -> Notice {
        Notice {
            why: Why::Test,
            role: TEST_ROLE.to_string(),
            title: TEST_TITLE.to_string(),
            thread: None,
            expires_at: None,
        }
    }

    fn in_thread(why: Why, role: &str, title: &str, thread: Option<i64>) -> Notice {
        Notice {
            why,
            role: role.to_string(),
            title: cut(title, TITLE_MAX_BYTES).to_string(),
            thread,
            expires_at: None,
        }
    }

    /// The bytes encrypted to a device: the role, the title and the
    /// thread's id, and nothing else.
    pub fn payload(&self) -> Vec<u8> {
        json!({ "role": self.role, "title": self.title, "thread": self.thread })
            .to_string()
            .into_bytes()
    }

    /// The `Urgency` header.
    pub fn urgency(&self) -> &'static str {
        match self.why {
            Why::Permission => "high",
            _ => "normal",
        }
    }

    /// The `TTL` header, in seconds: the time left before a permission card
    /// expires, else four hours. `None` once a card has expired.
    pub fn ttl(&self, now: Timestamp) -> Option<u64> {
        match self.expires_at {
            Some(expires_at) => {
                let left = expires_at.0.checked_sub(now.0).filter(|left| *left > 0)?;
                Some(u64::try_from(left / 1000).unwrap_or(0))
            }
            None => Some(OTHER_TTL.as_secs()),
        }
    }

    fn switched_on(&self, switches: PushSwitches) -> bool {
        match self.why {
            Why::Permission => switches.permission,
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
    if post.sender == OWNER || post.kind == PostKind::Event {
        return Ok(None);
    }
    let to_owner = post.addressee == OWNER || post.addressee == "all";
    let topic = match store.topic(post.id) {
        Ok(topic) => topic,
        // An alert to all is a post in no thread: it is sent with its
        // headline and no thread. Any other post in no thread is not the
        // owner's.
        Err(StoreError::NotInTopic(_)) if post.kind == PostKind::Alert && to_owner => {
            let title = post
                .headline
                .as_deref()
                .unwrap_or_else(|| post.body.lines().next().unwrap_or(""));
            return Ok(Some(Notice::in_thread(
                Why::Alert,
                &post.sender,
                title,
                None,
            )));
        }
        Err(StoreError::NotInTopic(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let root = topic.root.id;
    if store.muted(root, OWNER)? {
        return Ok(None);
    }
    let title = topic.title();
    let why = if post.kind == PostKind::Alert && to_owner {
        Why::Alert
    } else if topic.owed_at(post.id, OWNER) {
        Why::NeedsYou
    } else if topic.members.iter().any(|member| member == OWNER) {
        Why::Reply
    } else {
        return Ok(None);
    };
    Ok(Some(Notice::in_thread(
        why,
        &post.sender,
        &title,
        Some(root),
    )))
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
    headers.insert(
        "Urgency",
        ureq::http::HeaderValue::from_static(notice.urgency()),
    );
    Ok(request)
}

/// A push service's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    /// `Retry-After`, in seconds, when the answer gave one.
    pub retry_after: Option<Duration>,
}

/// How a request reaches a push service.
pub trait Transport: Send + Sync {
    /// Send `request`; `Err` when no answer came, within the limit or at all.
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String>;
}

/// The transport `yardd` uses: one request, no redirect followed, ended at
/// its limit.
pub struct Live {
    agent: ureq::Agent,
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
        Live { agent }
    }
}

impl Transport for Live {
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String> {
        let response = self.agent.run(request).map_err(|error| error.to_string())?;
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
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

    fn take_tests(&self) -> usize {
        std::mem::take(&mut self.lock().tests)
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
    pub config: Config,
    pub clock: Arc<dyn Clock>,
    pub hub: Arc<Hub>,
    pub transport: Arc<dyn Transport>,
    /// The newest post and confirm record already looked at.
    seen_post: i64,
    seen_record: i64,
    /// When each thread was last sent a notification.
    last_per_thread: HashMap<i64, Duration>,
    retries: Vec<Retry>,
}

/// How often the sender looks for what to send.
const EVERY: Duration = Duration::from_secs(1);

impl Pusher {
    /// A sender that sends only for what is written after `store`'s
    /// present.
    pub fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        hub: Arc<Hub>,
        transport: Arc<dyn Transport>,
        store: &Store,
    ) -> Result<Pusher, StoreError> {
        Ok(Pusher {
            config,
            clock,
            hub,
            transport,
            seen_post: store.last_post_id()?,
            seen_record: last_record(store)?,
            last_per_thread: HashMap::new(),
            retries: Vec::new(),
        })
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
    pub fn tick(&mut self, store: &Store) -> Result<(), StoreError> {
        for _ in 0..self.hub.take_tests() {
            self.notify(store, &Notice::test())?;
        }
        for post in store.posts_after(self.seen_post)? {
            self.seen_post = post.id;
            if let Some(notice) = notice_for(store, &post)? {
                self.notify(store, &notice)?;
            }
        }
        for answer in store.pending_answers()? {
            if answer.record.row <= self.seen_record {
                continue;
            }
            self.seen_record = answer.record.row;
            let Some(thread) = answer.decision.topic else {
                continue;
            };
            if store.muted(store.topic(thread)?.root.id, OWNER)? {
                continue;
            }
            let topic = store.topic(thread)?;
            let role = answer.decision.recorded_by.as_deref().unwrap_or(YARDD);
            let notice =
                Notice::in_thread(Why::NeedsYou, role, &topic.title(), Some(topic.root.id));
            self.notify(store, &notice)?;
        }
        let now = self.clock.monotonic();
        let (due, later) = std::mem::take(&mut self.retries)
            .into_iter()
            .partition::<Vec<_>, _>(|retry| retry.due <= now);
        self.retries = later;
        if !due.is_empty() {
            let key = self.key()?;
            for retry in due {
                if let Some(device) = store.push_device(retry.device)? {
                    self.send(store, &key, &device, &retry.notice, retry.failed)?;
                }
            }
        }
        Ok(())
    }

    /// Send `notice` to each device the rules let it reach: the switches,
    /// then one per thread in a minute, then the devices not in view. A
    /// test passes every rule; a permission card passes the minute.
    pub fn notify(&mut self, store: &Store, notice: &Notice) -> Result<(), StoreError> {
        if !notice.switched_on(store.push_switches()?) {
            return Ok(());
        }
        let now = self.clock.monotonic();
        if let (Some(thread), Why::NeedsYou | Why::Alert | Why::Reply) = (notice.thread, notice.why)
        {
            if self
                .last_per_thread
                .get(&thread)
                .is_some_and(|at| now.saturating_sub(*at) < ONE_PER_THREAD)
            {
                return Ok(());
            }
            self.last_per_thread.insert(thread, now);
        }
        let devices: Vec<PushDevice> = store
            .push_devices()?
            .into_iter()
            .filter(|device| notice.why == Why::Test || !self.hub.in_view(device.id, now))
            .collect();
        if devices.is_empty() {
            return Ok(());
        }
        let key = self.key()?;
        for device in devices {
            self.send(store, &key, &device, notice, 0)?;
        }
        Ok(())
    }

    fn key(&self) -> Result<PushKey, StoreError> {
        PushKey::open(&key_path(&self.config))
            .map_err(|error| StoreError::Board(format!("the push key: {error}")))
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
        let Some(console) = &self.config.console else {
            return Ok(());
        };
        let Some(contact) = &console.push_contact else {
            return Ok(());
        };
        let Some(ttl) = notice.ttl(self.clock.now()) else {
            return Ok(());
        };
        let request = match request(key, contact, &console.push_hosts, device, notice, ttl) {
            Ok(request) => request,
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

fn last_record(store: &Store) -> Result<i64, StoreError> {
    Ok(store
        .pending_answers()?
        .iter()
        .map(|answer| answer.record.row)
        .max()
        .unwrap_or(0))
}

#[cfg(test)]
mod tests;
