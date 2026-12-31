//! Durable notification progress and delivery to each device.

use super::*;
use crate::store::NewAppNotification;
use serde::{Deserialize, Serialize};

/// A send to try again.
#[derive(Clone, Serialize, Deserialize)]
struct Retry {
    device: i64,
    notice: Notice,
    /// How many tries have failed.
    failed: usize,
    due: Timestamp,
    post: Option<i64>,
    born: Timestamp,
}

#[derive(Serialize, Deserialize)]
struct Delivery {
    seen_post: i64,
    seen_records: HashSet<i64>,
    retries: Vec<Retry>,
}

/// The thread that sends notifications.
pub(crate) struct Pusher {
    /// The config as of the last tick: taken again from `live`, when there
    /// is one, at the start of each tick.
    pub(crate) config: Config,
    live: Option<crate::config::Live>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) hub: Arc<Hub>,
    pub(crate) transport: Arc<dyn Transport>,
    /// The newest post already handled.
    seen_post: i64,
    /// The records to confirm already handled, by row, while each is still
    /// to confirm. Rows, not a high-water mark: `pending_answers` is in
    /// the order the owner said them, which is not the order written.
    seen_records: HashSet<i64>,
    /// When each thread was last sent a notification.
    last_per_thread: HashMap<i64, Duration>,
    retries: Vec<Retry>,
    source: Option<i64>,
    born: Timestamp,
    /// The signed token sends to the app carry.
    tokens: apns::Tokens,
    /// Why push to the app was last found off, logged once per change.
    apns_off: Option<String>,
}

/// How often the sender looks for what to send.
const EVERY: Duration = Duration::from_secs(1);

impl Pusher {
    /// Recover committed progress, or begin at the newest post on the
    /// first start. End subscriptions made under an old key or origin.
    pub(crate) fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        hub: Arc<Hub>,
        transport: Arc<dyn Transport>,
        store: &Store,
    ) -> Result<Pusher, StoreError> {
        let delivery = match store.push_delivery()? {
            Some(state) => serde_json::from_str::<Delivery>(&state)?,
            None => Delivery {
                seen_post: store.last_post_id()?,
                seen_records: store
                    .pending_answers()?
                    .iter()
                    .map(|answer| answer.record.row)
                    .collect(),
                retries: Vec::new(),
            },
        };
        let born = clock.now();
        let pusher = Pusher {
            config,
            live: None,
            clock,
            hub,
            transport,
            seen_post: delivery.seen_post,
            seen_records: delivery.seen_records,
            last_per_thread: HashMap::new(),
            retries: delivery.retries,
            source: None,
            born,
            tokens: apns::Tokens::default(),
            apns_off: None,
        };
        pusher.save(store)?;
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
    pub(crate) fn following(mut self, live: crate::config::Live) -> Pusher {
        self.live = Some(live);
        self
    }

    pub(crate) fn run(mut self) {
        loop {
            let done = Store::open_configured(&self.config, self.clock.clone())
                .and_then(|store| self.tick(&store));
            if let Err(error) = done {
                eprintln!("yardd: notifications: {error}");
            }
            std::thread::sleep(EVERY);
        }
    }

    fn save(&self, store: &Store) -> Result<(), StoreError> {
        store.save_push_delivery(&serde_json::to_string(&Delivery {
            seen_post: self.seen_post,
            seen_records: self.seen_records.clone(),
            retries: self.retries.clone(),
        })?)
    }

    /// An old or read post is no longer worth delivering after recovery.
    fn eligible(
        &self,
        store: &Store,
        post: Option<i64>,
        born: Timestamp,
        notice: Option<&Notice>,
    ) -> Result<bool, StoreError> {
        if self.clock.now().0.saturating_sub(born.0) >= 3_600_000 {
            return Ok(false);
        }
        if let Some(id) = post {
            let post = store.post(id)?;
            let root = post.topic.unwrap_or(post.id);
            return Ok(!store.read_of(root)?.is_some_and(|(seen, _)| seen >= id));
        }
        if let Some(notice) = notice
            && let Some(name) = &notice.confirm
            && !store
                .pending_answers()?
                .iter()
                .any(|a| a.decision.name() == *name)
        {
            return Ok(false);
        }
        Ok(true)
    }

    /// Send what is due: the tests asked for, what the posts and records
    /// written since the last tick send, and the retries whose time came.
    /// A post or record counts as handled only once its notification is
    /// made, so an error leaves it for the next tick.
    pub(crate) fn tick(&mut self, store: &Store) -> Result<(), StoreError> {
        // The committed snapshot is authoritative, including after a failed save.
        let delivery: Delivery = serde_json::from_str(
            &store
                .push_delivery()?
                .ok_or_else(|| StoreError::Board("notification progress is missing".into()))?,
        )?;
        self.seen_post = delivery.seen_post;
        self.seen_records = delivery.seen_records;
        self.retries = delivery.retries;
        let last = self.last_per_thread.clone();
        let result = self.tick_inner(store);
        if result.is_err() {
            self.last_per_thread = last;
        }
        result
    }

    fn tick_inner(&mut self, store: &Store) -> Result<(), StoreError> {
        if let Some(live) = &self.live {
            self.config = (*live.get()).clone();
        }
        self.source = None;
        self.born = self.clock.now();
        store.expire_app_notifications(self.born.0)?;
        while self.hub.take_test() {
            let done = store.joined(|| {
                self.notify(store, &Notice::test())?;
                self.save(store)
            });
            if let Err(error) = done {
                self.hub.ask_test();
                return Err(error);
            }
        }
        for post in store.posts_after(self.seen_post)? {
            self.source = Some(post.id);
            self.born = post.at;
            let notice = match self.eligible(store, Some(post.id), post.at, None)? {
                true => notice_for(store, &post)?,
                false => None,
            };
            // Waiting rows and the progress past them commit together.
            store.joined(|| {
                if let Some(notice) = &notice {
                    self.notify(store, notice)?;
                }
                self.seen_post = post.id;
                self.save(store)
            })?;
        }
        self.source = None;
        self.born = self.clock.now();
        let pending = store.pending_answers()?;
        self.seen_records
            .retain(|row| pending.iter().any(|answer| answer.record.row == *row));
        for answer in pending {
            if self.seen_records.contains(&answer.record.row) {
                continue;
            }
            let notice = named(store, record_notice(store, &answer)?)?;
            store.joined(|| {
                if let Some(notice) = &notice {
                    self.notify(store, notice)?;
                }
                self.seen_records.insert(answer.record.row);
                self.save(store)
            })?;
        }
        self.save(store)?;
        self.send_due(store)
    }

    /// Send the retries whose time came. A retry stays queued until it is
    /// handled: an error, from the key or from one retry, puts that retry
    /// and every one not yet tried back for the next tick.
    fn send_due(&mut self, store: &Store) -> Result<(), StoreError> {
        let now = self.clock.now();
        let mut kept = Vec::new();
        for retry in &self.retries {
            if store.push_device(retry.device)?.is_some()
                && (retry.notice.why == Why::Test
                    || self.eligible(store, retry.post, retry.born, Some(&retry.notice))?)
            {
                kept.push(retry.clone());
            }
        }
        self.retries = kept;
        self.save(store)?;
        if !self.retries.iter().any(|retry| retry.due <= now) {
            return Ok(());
        }
        let key = self.key(store)?;
        // Keep every obligation in the committed snapshot until its answer
        // has been handled. A lost answer or failed save can duplicate a send.
        while let Some(index) = self.retries.iter().position(|retry| retry.due <= now) {
            let retry = self.retries.remove(index);
            self.source = retry.post;
            self.born = retry.born;
            self.retry(store, &key, &retry, self.clock.monotonic())?;
            self.save(store)?;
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
        if let (Some(thread), Why::NeedsYou | Why::Alert | Why::Reply) = (notice.thread, notice.why)
            && !store.is_subscribed(thread, OWNER)?
        {
            return Ok(true);
        }
        Ok(notice.why != Why::Test && device.is_some_and(|id| self.hub.in_view(id, now)))
    }

    /// Send `notice` to each device the rules let it reach: the switches and
    /// subscription, then one per thread in a minute, then the devices not in view.
    /// A test passes every rule. The minute counts only a notification that
    /// is sent.
    pub(crate) fn notify(&mut self, store: &Store, notice: &Notice) -> Result<(), StoreError> {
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
        let mut devices = Vec::new();
        if contact || app {
            // A key that cannot be read holds back no open app: the retries
            // are queued, and `send_due` reports the key and keeps them.
            if let Err(error) = self.key(store) {
                eprintln!("yardd: notifications: {error}");
            }
            for device in store.push_devices()? {
                let reached = if device.is_app() { app } else { contact };
                if reached && !self.held_back(store, notice, Some(device.id), now)? {
                    devices.push(device);
                }
            }
        }
        // An open app needs no setting and no key: where an Apple device
        // gets a request, it gets a row.
        let mut open_apps = Vec::new();
        for device in store.app_notification_devices()? {
            if !self.held_back(store, notice, Some(device.id), now)? {
                open_apps.push(device.id);
            }
        }
        if devices.is_empty() && open_apps.is_empty() {
            return Ok(());
        }
        self.queue_for_apps(store, &open_apps, notice)?;
        for device in devices {
            self.retries.push(Retry {
                device: device.id,
                notice: notice.clone(),
                failed: 0,
                due: self.clock.now(),
                post: self.source,
                born: self.born,
            });
        }
        if let Some(thread) = limited {
            self.last_per_thread.insert(thread, now);
        }
        Ok(())
    }

    /// One waiting row of `notice` for each of `devices`, in the words an
    /// Apple device shows once it has opened the sealed ones.
    fn queue_for_apps(
        &self,
        store: &Store,
        devices: &[i64],
        notice: &Notice,
    ) -> Result<(), StoreError> {
        let (subtitle, body) = apns::shown(notice);
        let content = NewAppNotification {
            title: notice.role.clone(),
            subtitle: subtitle.map(str::to_string),
            body: body.to_string(),
            thread: notice.thread,
            record: notice.confirm.clone(),
            created_at: self.clock.now().0,
        };
        for device in devices {
            store.enqueue_app_notification(*device, &content)?;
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
                due: Timestamp(
                    self.clock
                        .now()
                        .0
                        .saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX)),
                ),
                post: self.source,
                born: self.born,
            });
        }
        Ok(())
    }
}
