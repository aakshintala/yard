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
//! That target directory is `target/yard-live`. The QA driver (`src/qa.rs`) starts its `yardd` with
//! the same [`Live`].

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

/// `yardd` and the example, built once for every test in the run.
struct Built {
    yardd: PathBuf,
    yard: PathBuf,
    app_store: PathBuf,
}

fn built() -> &'static Built {
    static BUILT: OnceLock<Built> = OnceLock::new();
    BUILT.get_or_init(|| {
        let yard = Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard");
        // The test binary is `<target>/debug/deps/<name>`: yard builds in `<target>/yard-live`, so
        // it never waits on the lock of the build that runs this test.
        let exe = std::env::current_exe().unwrap();
        let target = exe.ancestors().nth(3).unwrap().join("yard-live");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(cargo)
            .args(["build", "--locked", "--bins", "--example", "app_store"])
            .current_dir(&yard)
            .env("CARGO_TARGET_DIR", &target)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "yard did not build:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Built {
            yardd: target.join("debug/yardd"),
            yard: target.join("debug/yard"),
            app_store: target.join("debug/examples/app_store"),
        }
    })
}

/// A running `yardd` on a store of its own, killed and its directory removed when dropped.
pub(crate) struct Live {
    dir: PathBuf,
    pub(crate) origin: String,
    pub(crate) http: Arc<Http>,
    /// Flywheel's token, which `yard post` sends.
    role: String,
    /// The token of a running activation of flywheel, which asks permissions.
    activation: String,
    daemon: Child,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Live {
    pub(crate) fn start(name: &str) -> Live {
        // The port is free when chosen, and another process may take it before `yardd` binds it:
        // `yardd` then exits, and the whole start is tried again on a new port and a new store.
        for attempt in 0..5 {
            if let Some(live) = Live::try_start(&format!("{name}{attempt}")) {
                return live;
            }
        }
        panic!("yardd did not start in 5 tries");
    }

    fn try_start(name: &str) -> Option<Live> {
        let built = built();
        let dir = std::env::temp_dir().join(format!("yard-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let out = run(&built.app_store, |c| c.arg(&dir).arg(port.to_string()));
        let mut lines = out.lines();
        let session = lines.next().unwrap();
        let role = lines.next().unwrap();
        let activation = lines.next().unwrap();
        let daemon = Command::new(&built.yardd)
            .arg("--config")
            .arg(dir.join("yard.toml"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let origin = format!("http://127.0.0.1:{port}");
        let http = Arc::new(Http::new());
        http.set_token(&origin, Some(session.into()));
        let mut live = Live {
            dir,
            origin,
            http,
            role: role.into(),
            activation: activation.into(),
            daemon,
        };
        let start = Instant::now();
        while nav::get(&*live.http, &live.origin).is_err() {
            if live.daemon.try_wait().unwrap().is_some() {
                return None;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "yardd never answered"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(live)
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

    /// A tool call flywheel's activation puts to the owner, as `yard supervise` does: the
    /// process waits for the answer, `command` its Bash input. `yardd` has the request once it
    /// has run a moment.
    pub(crate) fn ask_permission(&self, command: &str) -> Child {
        use std::io::Write;
        let input = json!({
            "tool": "Bash", "input": command, "removed": 0,
            "reason": "The release needs the tag pushed.", "input_hash": "live",
        });
        let mut child = Command::new(&built().yard)
            .arg("--config")
            .arg(self.dir.join("yard.toml"))
            .args(["activation", "permission", "ask"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("YARD_URL", &self.origin)
            .env("YARD_TOKEN", &self.activation)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.to_string().as_bytes()).unwrap();
        child
    }

    /// The thread and request id of a permission waiting on the owner, once `yardd` has it,
    /// leaving out the requests in `known`: the one a new asker made is the one not known.
    pub(crate) fn waiting_permission(&self, asker: &mut Child, known: &[String]) -> (u64, String) {
        let start = Instant::now();
        loop {
            let owed = needs_you::get(&*self.http, &self.origin).unwrap();
            for topic in &owed.topics {
                let read = thread::get(&*self.http, &self.origin, topic.id).unwrap();
                let card = read
                    .posts
                    .iter()
                    .filter_map(|p| p.permission.as_ref())
                    .find(|c| c.state == "waiting" && !known.contains(&c.key()));
                if let Some(card) = card {
                    return (topic.id, card.key());
                }
            }
            if start.elapsed() > Duration::from_secs(30) || asker.try_wait().unwrap().is_some() {
                let mut said = String::new();
                for pipe in [
                    asker.stdout.as_mut().map(|p| p as &mut dyn std::io::Read),
                    asker.stderr.as_mut().map(|p| p as &mut dyn std::io::Read),
                ]
                .into_iter()
                .flatten()
                {
                    let _ = std::io::Read::read_to_string(pipe, &mut said);
                }
                panic!("no permission waits: {owed:?}; the asker said: {said}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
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
        let mut device = device(size, Profile::None);
        device.now = now;
        device.phone = phone;
        let fetch: Arc<dyn Fetch> = self.http.clone();
        let mut rt = headless(ui::app(fetch, kept(&self.origin), device), size);
        rt.frame(0.0);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }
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
    let out = args(&mut command).output().unwrap();
    assert!(
        out.status.success(),
        "{command:?}: {}",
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
    thread::seen(fetch, origin, id, note).unwrap();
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
    // App 7: a permission request from a running activation, allowed, and the process that
    // asked it hears the answer.
    let mut asker = live.ask_permission("git push origin v1.2");
    let (topic, request) = live.waiting_permission(&mut asker, &[]);
    let read = thread::get(fetch, origin, topic).unwrap();
    let card = read
        .posts
        .iter()
        .find_map(|p| p.permission.as_ref())
        .unwrap();
    assert_eq!(
        (card.tool.as_str(), card.input.as_str()),
        ("Bash", "git push origin v1.2")
    );
    thread::permission(fetch, origin, &request, true, "").unwrap();
    let read = thread::get(fetch, origin, topic).unwrap();
    let card = read
        .posts
        .iter()
        .find_map(|p| p.permission.as_ref())
        .unwrap();
    assert_eq!(card.state, "allowed");
    let out = asker.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("allowed"),
        "{said} {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
        has(rt, &format!("owed-{asked}"))
    });
    assert!(
        shows(&rt, "Keep the phone build?"),
        "the question's title: {:?}",
        texts(&rt)
    );
    let later = live.ask("Ship the phone build?");
    redrawn(&mut rt, "a new question in Needs you", |rt| {
        has(rt, &format!("owed-{later}"))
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
    crate::ui_tests::tap(&mut rt, &format!("entry-{id}"));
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
        has(rt, &format!("channel-{slug}")) && has(rt, "needs-you")
    });
    // The Mac opens General: the Inbox row brings the owed questions to the main column.
    inbox(&mut rt);
    redrawn(&mut rt, "the question", |rt| {
        has(rt, &format!("owed-{asked}"))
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
        has(rt, &format!("owed-{later}"))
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
