//! The app against a running `yardd` (t-345, app.md): the client's writes of App 4 to 7 sent to
//! the real server and read back, and Home on the iPhone, the Mac's left column, a channel, a
//! thread and a question card drawn from what `yardd` holds and redrawn when its store changes.
//!
//! The app shares no crate with `yardd`, so the test builds `yardd` and `yard/examples/app_store.rs`
//! with Cargo into a target directory of their own (beside the app's), starts `yardd` on a store
//! the example fills and signs the owner in to, and changes the store with the example while
//! `yardd` runs. That the fixtures match the server's reads is yard's own tests' (the console
//! tests rebuild each fixture from a store), so this test does not compare them again (P-4552).
//!
//! That target directory is `target/yard-live`. Every test process builds into it (nextest runs each
//! test in its own), and cargo on macOS replaces its outputs even when nothing changed, so no test
//! starts a program from there: each process takes its own under `yard-live/run/<pid>`, and builds
//! and takes them under one lock (t-1528). The QA driver (`src/qa.rs`) starts its `yardd` with
//! the same [`Live`].

use std::fs::File;

mod enrol_journey;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rune::Runtime;
use serde_json::json;

use crate::client::picture;
use crate::client::topics::{self, Channel, NewThread};
use crate::client::{Fetch, Http, Method, nav, needs_you, thread};
use crate::platform::NoPasskey;
use crate::profile::Profile;
use crate::ui::channel::Place;
use crate::ui::{self, Screen, State, home};
use crate::ui_tests::{MAC, PHONE, device, has, headless, home_settled, inbox, kept, texts, until};

mod journey;
mod message_journeys;

#[test]
#[ignore = "build the web bundle and set YARD_WEB_DIR before running"]
fn web_bundle_from_yardd() {
    let dir = std::env::var_os("YARD_WEB_DIR").expect("YARD_WEB_DIR is required");
    let live = Live::start_with_web("web bundle", &built().yardd, Some(Path::new(&dir)));
    let status = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("web-test.mjs"))
        .arg(format!("{}/app/", live.origin))
        .status()
        .expect("node starts");
    assert!(status.success(), "browser test failed");
}

/// `yardd`, `yard` and the example: this process's own, built once for its tests.
struct Built {
    yardd: PathBuf,
    yard: PathBuf,
    app_store: PathBuf,
}

fn built() -> &'static Built {
    static BUILT: OnceLock<Built> = OnceLock::new();
    BUILT.get_or_init(|| {
        let target = target();
        build_and_take(&target, || own_dir(&target.join("run")), || ())
    })
}

/// The target directory yard builds in. The test binary is `<target>/debug/deps/<name>`: yard
/// builds in `<target>/yard-live`, so it never waits on the lock of the build that runs this test.
fn target() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().nth(3).unwrap().join("yard-live")
}

/// The same sanitized Cargo build as nextest's setup, with the caller holding [`lock`].
fn build_command(target: &Path) -> Command {
    let mut command = Command::new("python3");
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/live-build.py"))
        .arg("--locked-target")
        .arg(target)
        .stdin(Stdio::null());
    command
}

/// Builds yard in `target` and takes its programs into the directory `own` makes, all under
/// [`lock`]. `held` runs before the build and after the last program is taken, for the test of
/// that.
fn build_and_take(target: &Path, own: impl FnOnce() -> PathBuf, held: impl Fn()) -> Built {
    let _lock = lock(target);
    held();
    let out = build_command(target).output().unwrap();
    assert!(
        out.status.success(),
        "yard did not build:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let own = own();
    let take = |from: &str, name: &str| {
        let (from, to) = (target.join("debug").join(from), own.join(name));
        // As cargo takes its own outputs: a copy on macOS (a clone, which takes no space),
        // where hard linked programs can be killed, and a hard link elsewhere.
        if cfg!(target_os = "macos") {
            std::fs::copy(&from, &to).map(drop).unwrap();
        } else {
            std::fs::hard_link(&from, &to).unwrap();
        }
        to
    };
    let built = Built {
        yardd: take("yardd", "yardd"),
        yard: take("yard", "yard"),
        app_store: take("examples/app_store", "app_store"),
    };
    held();
    built
}

/// The lock of `yard-live`, held until the file is dropped: no process builds there while another
/// builds or takes the programs.
fn lock(target: &Path) -> File {
    std::fs::create_dir_all(target).unwrap();
    let file = File::create(target.join("app-tests.lock")).unwrap();
    file.lock().unwrap();
    file
}

/// A new directory for this process under `run`, after removing those of processes that have
/// ended: each holds the lock on its `alive` file for as long as it runs. Call it under [`lock`].
fn own_dir(run: &Path) -> PathBuf {
    static ALIVE: OnceLock<File> = OnceLock::new();
    std::fs::create_dir_all(run).unwrap();
    for entry in std::fs::read_dir(run).unwrap() {
        let dir = entry.unwrap().path();
        let ended = File::open(dir.join("alive")).map_or(true, |f| f.try_lock().is_ok());
        if ended {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    let own = run.join(std::process::id().to_string());
    std::fs::create_dir(&own).unwrap();
    let alive = File::create(own.join("alive")).unwrap();
    alive.lock().unwrap();
    ALIVE.set(alive).unwrap();
    own
}

/// A running `yardd` on a store of its own, killed and its directory removed when dropped.
pub(crate) struct Live {
    dir: PathBuf,
    pub(crate) origin: String,
    pub(crate) http: Arc<Http>,
    /// Flywheel's token, which `yard post` sends.
    role: String,
    session: String,
    daemon: Child,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Stores started by this process: each start takes the next count, so no two folders match.
static STORES: AtomicUsize = AtomicUsize::new(0);

/// Retry starts with a newly chosen port, returning the last failure after five attempts.
fn retry_start<T>(mut start: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for _ in 0..5 {
        match start() {
            Ok(live) => return Ok(live),
            Err(stderr) => last = stderr,
        }
    }
    Err(last)
}

#[test]
fn start_retries_a_taken_port() {
    let mut attempts = 0;
    let result = retry_start(|| {
        attempts += 1;
        if attempts < 5 {
            Err("port taken".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(result, Ok(()));
    assert_eq!(attempts, 5);
}

impl Live {
    /// Starts `yardd` on a store of its own. `name` says who asked; it only reaches the panic.
    pub(crate) fn start(name: &str) -> Live {
        Live::start_with(name, &built().yardd)
    }

    /// As [`Live::start`], with `yardd` as the program to run in place of the built one.
    fn start_with(name: &str, yardd: &Path) -> Live {
        Self::start_with_web(name, yardd, None)
    }

    fn start_with_web(name: &str, yardd: &Path, web_dir: Option<&Path>) -> Live {
        // A port can be taken between selection and bind; use a fresh store and port each time.
        retry_start(|| Live::try_start_web(yardd, web_dir)).unwrap_or_else(|last| {
            panic!("yardd did not start in 5 tries for {name}; its last stderr:\n{last}")
        })
    }

    /// One start: yardd, or its stderr when it exited before it answered.
    fn try_start_web(yardd: &Path, web_dir: Option<&Path>) -> Result<Live, String> {
        let built = built();
        // The folder holds the pid and a count, never the caller's name: `yardd`'s socket is
        // `<dir>/yardd.sock`, and macOS takes at most 103 bytes of a path (t-1375).
        let count = STORES.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("yard-live-{}-{count}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let out = run(&built.app_store, |c| c.arg(&dir).arg(port.to_string()));
        if let Some(web_dir) = web_dir {
            let config = dir.join("yard.toml");
            let text = std::fs::read_to_string(&config).unwrap();
            let value =
                serde_json::to_string(web_dir.to_str().expect("web directory must be UTF-8"))
                    .unwrap();
            assert!(text.contains("\n[console]\n"));
            std::fs::write(
                &config,
                text.replacen(
                    "\n[console]\n",
                    &format!("\n[console]\nweb_dir = {value}\n"),
                    1,
                ),
            )
            .unwrap();
        }
        let mut lines = out.lines();
        let session = lines.next().unwrap();
        let role = lines.next().unwrap();
        // A file, not a pipe: `yardd` writes for as long as it runs, and nothing reads a pipe here.
        let stderr_path = dir.join("yardd.err");
        let daemon = spawn_daemon(yardd, &dir);
        let origin = format!("http://127.0.0.1:{port}");
        let http = Arc::new(Http::new());
        http.set_token(&origin, Some(session.into()));
        let mut live = Live {
            dir,
            origin,
            http,
            role: role.into(),
            session: session.into(),
            daemon,
        };
        let start = Instant::now();
        while nav::get(&*live.http, &live.origin).is_err() {
            if live.daemon.try_wait().unwrap().is_some() {
                return Err(std::fs::read_to_string(&stderr_path).unwrap_or_default());
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "yardd never answered"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(live)
    }

    /// A post from flywheel through `yard post`, which `yardd` writes: its id.
    pub(crate) fn post(&self, args: &[&str]) -> u64 {
        let out = run(&built().yard, |c| {
            c.arg("--config")
                .arg(self.dir.join("yard.toml"))
                .args(["post", "--from", "flywheel"])
                .args(args)
                .env("YARD_TOKEN", &self.role)
        });
        out.parse()
            .unwrap_or_else(|_| panic!("not a post id: {out}"))
    }

    /// A question from flywheel to the owner, which opens a thread: its id.
    pub(crate) fn ask(&self, title: &str) -> u64 {
        self.ask_kept(title, false)
    }

    /// As [`Live::ask`], a keep-list question when `keep_list`, which is answered signed.
    fn ask_kept(&self, title: &str, keep_list: bool) -> u64 {
        let body = json!({
            "topic": "yard",
            "keep_list": keep_list,
            "title": title,
            "context": [],
            "options": [
                {"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []},
                {"key": "B", "label": "No", "recommended": false, "for": [], "against": []},
            ],
            "recommendation": "A.",
        });
        let body = body.to_string();
        self.post(&["--to", "owner", "--kind", "question", "--text", &body])
    }

    /// A question to the owner with a form card, as `yard post --card` posts one: its id.
    pub(crate) fn ask_card(&self, title: &str) -> u64 {
        let card = json!({
            "fields": [
                {"key": "day", "label": "Day", "type": "date"},
                {"key": "note", "label": "Anything to keep running", "lines": "many", "type": "text"},
            ],
            "buttons": [
                {"id": "go", "label": "Schedule it", "primary": true, "says": "Schedule the window"},
                {"id": "skip", "label": "Not this week", "says": "No window this week"},
            ],
            "values": {"day": "2026-12-10", "note": ""},
        });
        let file = self.dir.join("card.json");
        std::fs::write(&file, card.to_string()).unwrap();
        let body = json!({
            "topic": "yard", "keep_list": false, "title": title,
            "context": [], "options": [], "recommendation": "Go.",
        })
        .to_string();
        let file = file.display().to_string();
        self.post(&[
            "--to", "owner", "--kind", "question", "--card", &file, "--text", &body,
        ])
    }

    /// A reply from flywheel in thread `id`, to its last post: the reply's id.
    pub(crate) fn note(&self, id: u64, text: &str) -> u64 {
        let read = thread::get(&*self.http, &self.origin, id).unwrap();
        let to = read.posts.last().unwrap().id.to_string();
        self.post(&["--kind", "post", "--reply-to", &to, "--text", text])
    }

    /// Opens a piece of work as the console's New channel does: its slug.
    pub(crate) fn work(&self, name: &str) -> String {
        let body = json!({ "name": name, "scope": "The app reads yardd." }).to_string();
        let url = format!("{}/api/works", self.origin);
        picture::write(&*self.http, Method::Json, &url, body.as_bytes()).unwrap();
        let nav = nav::get(&*self.http, &self.origin).unwrap();
        let work = nav.works.iter().find(|w| w.name == name);
        work.unwrap_or_else(|| panic!("{name} is not in the nav: {nav:?}"))
            .slug
            .clone()
    }

    /// Starts a thread in `slug`, tagging flywheel, through the client: its id, read back.
    pub(crate) fn thread(&self, slug: &str, text: &str) -> u64 {
        let new = NewThread {
            text: text.into(),
            work: Some(slug.into()),
            tags: vec!["flywheel".into()],
            ..NewThread::default()
        };
        topics::start(&*self.http, &self.origin, &new).unwrap();
        let page = topics::get(&*self.http, &self.origin, &Channel::Work(slug.into()), None);
        let page = page.unwrap();
        page.topics
            .iter()
            .find(|t| t.root_text.contains(text) || t.title.contains(text))
            .unwrap_or_else(|| panic!("the thread is not in its channel: {page:?}"))
            .id
    }

    /// The app on this `yardd`, at `size`, with the real clock.
    pub(crate) fn app(&self, size: (f32, f32)) -> Runtime<State> {
        self.app_on(size, size == PHONE)
    }

    /// The app on this `yardd`, at `size`, laid out as on iPhone when `phone`.
    pub(crate) fn app_on(&self, size: (f32, f32), phone: bool) -> Runtime<State> {
        app_at(self.http.clone(), &self.origin, size, phone)
    }
}

/// The app reading `origin` through `http`, once Home has landed.
fn app_at(http: Arc<Http>, origin: &str, size: (f32, f32), phone: bool) -> Runtime<State> {
    let mut device = device(size, Profile::None);
    device.now = now;
    device.phone = phone;
    let fetch: Arc<dyn Fetch> = http;
    let mut rt = headless(ui::app(fetch, kept(origin), device), size);
    rt.frame(0.0);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

// A parallel fork can briefly inherit a writer for a program before it execs.
fn retry_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..100 {
        match start() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
    start()
}

fn spawn_daemon(yardd: &Path, dir: &Path) -> Child {
    let mut command = Command::new(yardd);
    command
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("TZ", "UTC")
        .env("YARD_TEST_PUSH_CAPTURE", dir.join("push.jsonl"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(File::create(dir.join("yardd.err")).unwrap()));
    retry_busy(|| command.spawn()).unwrap()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Runs `program` with no environment but a plain `PATH`, so the lane's own `YARD_URL` and
/// `YARD_TOKEN` never reach it: its output, trimmed.
fn run(program: &Path, args: impl FnOnce(&mut Command) -> &mut Command) -> String {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null());
    args(&mut command);
    let out = retry_busy(|| command.output()).unwrap();
    assert!(
        out.status.success(),
        "{command:?} ended with {}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

/// Draws frames, each a list's reading interval apart, until `done` holds.
fn redrawn(rt: &mut Runtime<State>, what: &str, done: impl Fn(&Runtime<State>) -> bool) {
    let start = Instant::now();
    while !done(rt) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{what} never showed: {:?}",
            texts(rt)
        );
        rt.frame(home::EVERY + 1.0);
        std::thread::sleep(Duration::from_millis(20));
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd() {
    let live = Live::start("writes");
    let (fetch, origin) = (&*live.http, live.origin.as_str());
    let slug = live.work("Live writes");

    // App 5: a thread started in a channel is in it.
    let id = live.thread(&slug, "Is the live test green?");
    let read = thread::get(fetch, origin, id).unwrap();
    assert_eq!(read.work.as_deref(), Some(slug.as_str()));
    assert_eq!(read.posts[0].sender, "owner");

    // App 6: a role's reply leaves the thread unread; the owner's last look clears it; then a
    // reply of the owner's own reads back.
    let note = live.note(id, "It is.");
    let unread = || {
        let page = topics::get(fetch, origin, &Channel::Work(slug.clone()), None).unwrap();
        page.topics.iter().find(|t| t.id == id).unwrap().unread
    };
    assert!(unread(), "a role's reply leaves the thread unread");
    thread::seen(fetch, origin, id, note, 0).unwrap();
    assert!(!unread(), "the owner's last look clears it");
    thread::reply(fetch, origin, id, "Thanks.", &[], Some(note), &[], None).unwrap();
    let read = thread::get(fetch, origin, id).unwrap();
    let last = read.posts.last().unwrap();
    assert_eq!(
        (last.sender.as_str(), last.text.as_str()),
        ("owner", "Thanks.")
    );

    // App 4 and 5: hidden, the channel leaves the sidebar; shown, it is back.
    let hidden = |on: bool| {
        let url = format!("{origin}/api/works/{slug}/hidden");
        let body = json!({ "hidden": on }).to_string();
        picture::write(fetch, Method::Json, &url, body.as_bytes()).unwrap();
        let nav = nav::get(fetch, origin).unwrap();
        nav.works.iter().find(|w| w.slug == slug).unwrap().hidden
    };
    assert!(hidden(true));
    assert!(!hidden(false));

    // App 7: a question card, answered, leaves Needs you and records its answer.
    let asked = live.ask("Ship the live test?");
    let owed = needs_you::get(fetch, origin).unwrap();
    assert!(owed.topics.iter().any(|o| o.id == asked), "{owed:?}");
    thread::answer(fetch, &NoPasskey, origin, asked, "A", "Ship it.", &[]).unwrap();
    let read = thread::get(fetch, origin, asked).unwrap();
    assert!(read.posts[0].answered.is_some(), "{:?}", read.posts[0]);
    let owed = needs_you::get(fetch, origin).unwrap();
    assert!(!owed.topics.iter().any(|o| o.id == asked), "{owed:?}");

    // App 7: a keep-list question is answered signed (no assertion is asked of this console).
    let kept = live.ask_kept("Keep it running?", true);
    thread::answer(fetch, &NoPasskey, origin, kept, "B", "", &[]).unwrap();
    let read = thread::get(fetch, origin, kept).unwrap();
    assert!(read.posts[0].answered.is_some(), "{:?}", read.posts[0]);

    // App 7: a form card's button and values.
    let form = live.ask_card("Schedule the window?");
    let read = thread::get(fetch, origin, form).unwrap();
    assert!(read.posts[0].form().is_some(), "{:?}", read.posts[0]);
    let values = json!({"day": "2026-12-11", "note": "the box"});
    let values = values.as_object().unwrap();
    thread::answer_card(fetch, &NoPasskey, origin, form, "go", values).unwrap();
    let read = thread::get(fetch, origin, form).unwrap();
    let answer = read.posts.iter().find_map(|p| p.card_answer.as_ref());
    let answer = answer.unwrap_or_else(|| panic!("no card answer: {read:?}"));
    assert_eq!(answer.source, "go");
    assert_eq!(answer.values["day"], "2026-12-11");
}

#[test]
fn an_open_system_says_down_and_recovers_with_the_changed_store() {
    let mut live = Live::start("recovery");
    let mut rt = live.app(PHONE);
    crate::ui_tests::tap(&mut rt, "home-system");
    redrawn(&mut rt, "the running System page", |rt| {
        shows(rt, "running") && has(rt, "system-list")
    });

    live.daemon.kill().unwrap();
    live.daemon.wait().unwrap();
    redrawn(&mut rt, "yardd not answering", |rt| {
        shows(rt, "yardd is not answering since ")
    });
    assert!(
        shows(&rt, "Last known at "),
        "last readings must be marked old: {:?}",
        texts(&rt)
    );
    assert!(has(&rt, "system-last-known"));

    // Change the store only after the sole writer has stopped, before restarting it.
    run(&built().app_store, |c| c.arg(&live.dir).arg("pause"));
    live.daemon = spawn_daemon(&built().yardd, &live.dir);
    redrawn(&mut rt, "the changed pause after recovery", |rt| {
        shows(rt, "Changed while down")
            && shows(rt, "Yard is paused")
            && !shows(rt, "yardd is not answering since ")
            && !shows(rt, "Last known at ")
    });
}

#[test]
fn the_phone_s_home_a_channel_a_thread_and_a_card_draw_what_yardd_holds() {
    let live = Live::start("phone");
    let slug = live.work("Live phone");
    let id = live.thread(&slug, "Where does the phone stand?");
    let asked = live.ask("Keep the phone build?");
    let mut rt = live.app(PHONE);

    // Home: the channel; the question the owner owes is under the Inbox row.
    assert!(has(&rt, &format!("channel-{slug}")), "{:?}", texts(&rt));
    assert!(
        shows(&rt, "Live phone"),
        "the channel's name: {:?}",
        texts(&rt)
    );
    inbox(&mut rt);
    redrawn(&mut rt, "the question", |rt| {
        has(rt, &format!("unread-{asked}"))
    });
    assert!(
        shows(&rt, "Keep the phone build?"),
        "the question's title: {:?}",
        texts(&rt)
    );
    let later = live.ask("Ship the phone build?");
    redrawn(&mut rt, "a new question in Needs you", |rt| {
        has(rt, &format!("unread-{later}"))
    });
    crate::ui_tests::tap(&mut rt, "back");
    redrawn(&mut rt, "Home again", |rt| {
        has(rt, &format!("channel-{slug}"))
    });

    // A channel: its thread, then a thread started under it while it is open.
    crate::ui_tests::tap(&mut rt, &format!("channel-{slug}"));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == Place::Channel(Channel::Work(slug.clone()), "Live phone".into())),
    );
    redrawn(&mut rt, "the channel's thread", |rt| {
        has(rt, &format!("entry-{id}"))
    });
    let other = live.thread(&slug, "And the Mac?");
    redrawn(&mut rt, "a new thread in the channel", |rt| {
        has(rt, &format!("entry-{other}")) && shows(rt, "And the Mac?")
    });
    assert!(
        shows(&rt, "Where does the phone stand?"),
        "the first thread's text: {:?}",
        texts(&rt)
    );

    // A thread: its post, then a role's reply written while it is open.
    let [x, y, _, h] = crate::ui_tests::rect(&rt, &format!("entry-{id}"));
    let (x, y) = (x + 60.0, y + (h / 2.0).min(20.0));
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(
            1,
            rune::TouchPhase::Moved,
            x + 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x + 300.0, y, 0.3);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == id),
    );
    redrawn(&mut rt, "the thread's post", |rt| {
        shows(rt, "Where does the phone stand?")
    });
    live.note(id, "On the shelf, charging.");
    redrawn(&mut rt, "a reply in the thread", |rt| {
        shows(rt, "On the shelf, charging.")
    });

    // A card: the question's options, then the answer given elsewhere.
    rt.update(|st, _| {
        ui::thread::open(
            st,
            live.origin.clone(),
            asked,
            "Keep the phone build?".into(),
        )
    });
    redrawn(&mut rt, "the question card", |rt| {
        has(rt, &format!("pick-{asked}-A")) && has(rt, &format!("option-{asked}-B"))
    });
    assert!(
        shows(&rt, "Yes") && shows(&rt, "No"),
        "the options' labels: {:?}",
        texts(&rt)
    );
    let fetch = &*live.http;
    thread::answer(
        fetch,
        &NoPasskey,
        &live.origin,
        asked,
        "B",
        "Not this week.",
        &[],
    )
    .unwrap();
    redrawn(&mut rt, "the answered card", |rt| {
        !has(rt, &format!("pick-{asked}-A")) && shows(rt, "Not this week.")
    });
    assert!(
        shows(&rt, "Keep the phone build?"),
        "the card keeps its question: {:?}",
        texts(&rt)
    );
}

#[test]
fn the_mac_s_left_column_draws_what_yardd_holds() {
    let live = Live::start("mac");
    let slug = live.work("Live mac");
    let asked = live.ask("Keep the Mac build?");
    let mut rt = live.app(MAC);
    redrawn(&mut rt, "the channel", |rt| {
        has(rt, &format!("channel-{slug}")) && has(rt, "recent")
    });
    // The Mac opens General: the Inbox row brings the owed questions to the main column.
    inbox(&mut rt);
    redrawn(&mut rt, "the question", |rt| {
        has(rt, &format!("unread-{asked}"))
    });
    assert!(
        shows(&rt, "Live mac"),
        "the channel's name: {:?}",
        texts(&rt)
    );
    assert!(
        shows(&rt, "Keep the Mac build?"),
        "the question's title: {:?}",
        texts(&rt)
    );

    // A question asked later shows in the column on the next read.
    let later = live.ask("Ship the Mac build?");
    redrawn(&mut rt, "a new question in the left column", |rt| {
        has(rt, &format!("unread-{later}"))
    });

    // A channel opened later shows in the column on the next read.
    let more = live.work("Live mac two");
    redrawn(&mut rt, "a new channel in the left column", |rt| {
        has(rt, &format!("channel-{more}")) && shows(rt, "Live mac two")
    });
    // Hidden from the console, it leaves.
    let url = format!("{}/api/works/{more}/hidden", live.origin);
    let body = json!({ "hidden": true }).to_string();
    picture::write(&*live.http, Method::Json, &url, body.as_bytes()).unwrap();
    redrawn(&mut rt, "the hidden channel gone", |rt| {
        !has(rt, &format!("channel-{more}"))
    });
}

/// `yardd`'s socket is `<store>/yardd.sock` and macOS takes at most 103 bytes of it, so a long
/// caller name must not lengthen the store's folder name (t-1375).
#[test]
fn a_long_caller_name_gets_a_short_store_folder() {
    let live = Live::start(&"n".repeat(40));
    let folder = live.dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        folder.len() <= 32,
        "the store's folder name is {} bytes: {folder}",
        folder.len()
    );
    // yardd's socket is `<temp dir>/<folder>/yardd.sock`, and macOS takes 103 bytes of it. The
    // check's temp dir is about 55 bytes, so the path must fit one of 70 bytes.
    let socket = 70 + "/".len() + folder.len() + "/yardd.sock".len();
    assert!(
        socket <= 103,
        "a 70-byte temp dir gives a {socket}-byte socket path"
    );
}

/// Two stores started by one process get two folders, so neither start can reuse the other's
/// (t-1375).
#[test]
fn two_stores_in_one_process_have_different_folders() {
    let first = Live::start("twice");
    let second = Live::start("twice");
    assert_ne!(first.dir, second.dir);
}

#[cfg(target_os = "linux")]
#[test]
fn a_busy_program_starts_after_its_writer_closes() {
    let dir = std::env::temp_dir().join(format!("yard-live-busy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stub = dir.join("true");
    std::fs::copy("/bin/true", &stub).unwrap();
    let writer = std::fs::OpenOptions::new().write(true).open(&stub).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(writer);
    });
    assert_eq!(run(&stub, |command| command), "");
    release.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A `yardd` that exits before it answers fails each start, and the panic shows the stderr of the
/// last start (t-1375).
#[test]
fn a_yardd_that_exits_before_answering_fails_with_its_stderr_in_the_panic() {
    let _alone = crate::ended::PANIC_TESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // The stub numbers its runs in a counter file, so each start's stderr names its attempt.
    let stub = std::env::temp_dir().join(format!("yard-live-stub-{}", std::process::id()));
    let count = stub.with_extension("count");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nn=$(cat '{0}' 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > '{0}'\n\
             echo \"stub yardd refused its socket: attempt $n\" >&2\nexit 1\n",
            count.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let failed = std::panic::catch_unwind(|| Live::start_with("stub", &stub));
    let _ = std::fs::remove_file(&stub);
    let _ = std::fs::remove_file(&count);
    let payload = failed
        .err()
        .expect("a yardd that exits must fail the start");
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(
        message.contains("yardd did not start in 5 tries"),
        "the panic: {message}"
    );
    assert!(
        message.contains("attempt 5"),
        "the last start's stderr is not in the panic: {message}"
    );
    assert!(
        !message.contains("attempt 4"),
        "an earlier start's stderr is in the panic: {message}"
    );
}

/// The programs a test starts are not replaced when another test's process builds yard, as each
/// nextest process does (t-1528). Cargo on macOS removes and copies its outputs on every build,
/// fresh or not. Linux hard links them and leaves a link that is already right, so the test first
/// puts a copy in each program's place, which is what macOS has there.
#[test]
fn another_process_s_build_leaves_the_programs_a_test_starts_in_place() {
    use std::os::unix::fs::MetadataExt;
    let built = built();
    let programs = [&built.yardd, &built.yard, &built.app_store];
    for program in programs {
        let copy = program.with_extension(format!("copy-{}", std::process::id()));
        std::fs::copy(program, &copy).unwrap();
        std::fs::rename(&copy, program).unwrap();
    }
    let files = || programs.map(|p| std::fs::metadata(p).unwrap().ino());
    let before = files();
    // As `built` does in another process: no build runs while a third takes the programs.
    let _lock = lock(&target());
    let status = build_command(&target()).status().unwrap();
    assert!(status.success());
    assert_eq!(files(), before, "replaced among {programs:?}");
}

/// App-specific Cargo variables must not invalidate the setup build's dependencies.
#[test]
fn app_cargo_environment_does_not_rebuild_the_prebuilt_programs() {
    let target = target();
    let _lock = lock(&target);
    let clean = build_command(&target)
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("CARGO_MANIFEST_LINKS")
        .env_remove("OUT_DIR")
        .env_remove("CARGO_PKG_NAME")
        .env_remove("CARGO_PKG_VERSION_MAJOR")
        .env_remove("CARGO_PKG_VERSION_MINOR")
        .env_remove("CARGO_PKG_VERSION_PATCH")
        .env_remove("CARGO_PKG_VERSION_PRE")
        .output()
        .unwrap();
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    let out = build_command(&target)
        .env("CARGO_MANIFEST_DIR", env!("CARGO_MANIFEST_DIR"))
        .env("CARGO_MANIFEST_LINKS", "app-link")
        .env("OUT_DIR", "app-output")
        .env("CARGO_PKG_NAME", "yard-app")
        .env("CARGO_PKG_VERSION_MAJOR", "999")
        .env("CARGO_PKG_VERSION_MINOR", "999")
        .env("CARGO_PKG_VERSION_PATCH", "999")
        .env("CARGO_PKG_VERSION_PRE", "test")
        .env("CARGO_PKG_EXTRA", "test")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    // A packed branch ref can independently make yard's build script rebuild the programs,
    // so their timestamps are not a measure of dependency freshness (D-2307-2).
    for line in stderr.lines().map(str::trim_start) {
        assert!(
            !line.starts_with("Compiling ") || line.starts_with("Compiling yard v"),
            "unexpected dependency rebuild: {stderr}"
        );
    }
}

/// No other process can build while one builds and takes the programs: at both ends of that, the
/// lock is refused to a second holder, which `flock` treats the same in this process as in
/// another (t-1528).
#[test]
fn building_and_taking_the_programs_holds_the_lock_from_end_to_end() {
    let target = target();
    let again = built().app_store.with_file_name("again");
    let checks = std::cell::Cell::new(0);
    build_and_take(
        &target,
        || {
            std::fs::create_dir(&again).unwrap();
            again.clone()
        },
        || {
            let other = File::open(target.join("app-tests.lock")).unwrap();
            assert!(other.try_lock().is_err(), "another process could build");
            checks.set(checks.get() + 1);
        },
    );
    assert_eq!(checks.get(), 2);
    std::fs::remove_dir_all(&again).unwrap();
}

/// A program that a signal ended printed nothing, so the panic names the signal (t-1528).
#[test]
#[should_panic(expected = "signal: 9")]
fn a_program_that_a_signal_ends_is_named_in_the_panic() {
    let _alone = crate::ended::PANIC_TESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    run(Path::new("/bin/sh"), |c| c.args(["-c", "kill -9 $$"]));
}
