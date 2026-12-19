//! Tests only: the QA driver (t-1027), which an exploratory QA job walks the app with. It starts
//! the app headless against a throwaway `yardd` seeded by `yard/examples/app_store.rs` (the
//! setup of [`crate::live_tests`]), reads one command a line and answers each with one JSON line.
//! Its grammar and replies are `app/AGENTS.md`, QA driver; the flows and brief the job follows are
//! `app/qa/`.
//!
//! It runs as an ignored test that reads stdin, [`drive_from_stdin`]; the test beside it walks one
//! flow through the same commands and writes a PNG.

use std::io::{BufRead, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::Child;
use std::time::Duration;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime, TouchPhase};
use serde_json::{Map, Value, json};

use crate::live_tests::Live;
use crate::ui::State;
use crate::ui_tests::{MAC, PHONE};

/// The iPad's size in points, portrait: an 11-inch iPad.
const IPAD: (f32, f32) = (834.0, 1194.0);

/// The narrowest iPhone the app supports, in points: the width `ui::cards` lays out for.
const NARROW: (f32, f32) = (320.0, 568.0);

/// The commands a run may send (D-1027-1, 4): the one after the last is refused.
pub(crate) const BUDGET: usize = 300;

/// One frame, as the tests draw them.
const FRAME: f64 = 1.0 / 60.0;

/// The frames drawn after each input, so what it changed is drawn before the reply.
const SETTLE: usize = 10;

type Reply = Result<Map<String, Value>, String>;

/// The app on a live `yardd`, and what the store steps started.
pub(crate) struct Driver {
    live: Live,
    rt: Runtime<State>,
    size: (f32, f32),
    shots: PathBuf,
    /// The `yard activation permission ask` processes still waiting on the owner.
    askers: Vec<Child>,
    sent: usize,
}

impl Drop for Driver {
    fn drop(&mut self) {
        for asker in &mut self.askers {
            let _ = asker.kill();
            let _ = asker.wait();
        }
    }
}

impl Driver {
    /// Starts `yardd` on a store of its own and the app on it at the iPhone's size. `shot`
    /// writes its PNGs to `shots`.
    pub(crate) fn start(shots: PathBuf) -> Driver {
        let live = Live::start("qa");
        let rt = live.app(PHONE);
        Driver {
            live,
            rt,
            size: PHONE,
            shots,
            askers: Vec::new(),
            sent: 0,
        }
    }

    /// Runs one command line and returns its reply, `{"ok":true,...}` or
    /// `{"ok":false,"error":"..."}`. A command that panics is answered as an error.
    pub(crate) fn line(&mut self, line: &str) -> Value {
        self.sent += 1;
        let reply = if self.sent > BUDGET {
            Err(format!("the run's budget of {BUDGET} commands is spent"))
        } else {
            std::panic::catch_unwind(AssertUnwindSafe(|| self.command(line.trim())))
                .unwrap_or_else(|panic| Err(format!("panicked: {}", said(&panic))))
        };
        match reply {
            Ok(mut fields) => {
                let mut out = Map::new();
                out.insert("ok".into(), true.into());
                out.append(&mut fields);
                Value::Object(out)
            }
            Err(error) => json!({ "ok": false, "error": error }),
        }
    }

    fn command(&mut self, line: &str) -> Reply {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        match verb {
            "size" => self.resize(rest),
            "elements" => Ok(fields(json!({ "elements": self.elements() }))),
            "tap" => self.tap(rest),
            "swipe" => self.swipe(rest),
            "type" => self.type_text(rest),
            "back" => self.back(),
            "frames" => {
                let n: usize = rest.parse().map_err(|_| "frames takes a count")?;
                self.frames(n);
                Ok(Map::new())
            }
            "shot" => self.shot(rest),
            "store" => self.store(rest),
            "" => Err("an empty line is not a command".into()),
            _ => Err(format!("no command {verb:?}")),
        }
    }

    /// `size iphone|narrow|ipad|mac`: the app started again at that size, on the same store, at
    /// Home. `narrow` is the narrowest iPhone the app supports, laid out as on iPhone.
    fn resize(&mut self, rest: &str) -> Reply {
        let (size, phone) = match rest {
            "iphone" => (PHONE, true),
            "narrow" => (NARROW, true),
            "ipad" => (IPAD, false),
            "mac" => (MAC, false),
            _ => return Err("size takes iphone, narrow, ipad or mac".into()),
        };
        self.rt = self.live.app_on(size, phone);
        self.size = size;
        Ok(fields(json!({ "w": size.0, "h": size.1 })))
    }

    /// Whether the device answers touch: the iPhone and the iPad.
    fn touch(&self) -> bool {
        self.size != MAC
    }

    /// Draws `n` frames, each a frame's time apart, letting reads off the UI thread land.
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.rt.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Each element drawn now that has a key or a label, visible and with a non-zero rect
    /// (D-943-2): not leaving, not faded out, and at least partly inside the window.
    fn visible(&self) -> Vec<ElementInfo> {
        let (w, h) = self.size;
        self.rt
            .elements()
            .into_iter()
            .filter(|e| {
                let [x, y, ew, eh] = e.rect;
                !e.exiting
                    && ew > 0.0
                    && eh > 0.0
                    && e.opacity * e.layer_opacity > 0.0
                    && x < w
                    && y < h
                    && x + ew > 0.0
                    && y + eh > 0.0
            })
            .filter(|e| e.key.is_some() || label(e).is_some())
            .collect()
    }

    fn elements(&self) -> Vec<Value> {
        self.visible()
            .iter()
            .map(|e| json!({ "key": e.key, "label": label(e), "rect": e.rect }))
            .collect()
    }

    /// The centre of the visible element keyed `key`.
    fn centre(&self, key: &str) -> Result<(f32, f32), String> {
        let found = self
            .visible()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key));
        let [x, y, w, h] = found
            .ok_or_else(|| format!("no visible element {key:?}"))?
            .rect;
        Ok((x + w / 2.0, y + h / 2.0))
    }

    /// `tap <key>` taps the element's centre; `tap <x> <y>` taps a point.
    fn tap(&mut self, rest: &str) -> Reply {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (x, y) = match words[..] {
            [key] => self.centre(key)?,
            [x, y] => match (x.parse(), y.parse()) {
                (Ok(x), Ok(y)) => (x, y),
                _ => return Err("tap takes a key, or x and y in points".into()),
            },
            _ => return Err("tap takes a key, or x and y in points".into()),
        };
        self.tap_at(x, y);
        Ok(fields(json!({ "at": [x, y] })))
    }

    /// A press and release at a point: a finger on the iPhone and the iPad, the pointer on the
    /// Mac, as Rune's own `click` presses.
    fn tap_at(&mut self, x: f32, y: f32) {
        self.rt.settle_all();
        self.rt.frame(FRAME);
        if self.touch() {
            self.rt.touch(1, TouchPhase::Started, x, y, 0.0);
            self.rt.touch(1, TouchPhase::Ended, x, y, 0.05);
        } else {
            self.rt.pointer_move(x, y);
            self.rt.pointer_down(x, y);
            self.rt.pointer_up(x, y);
        }
        self.frames(SETTLE);
    }

    /// `swipe <key> <dx>`: a finger drawn `dx` points across the element from its centre, in six
    /// moves over 0.35 s, as the swipe tests draw one.
    fn swipe(&mut self, rest: &str) -> Reply {
        let (key, dx) = rest.split_once(' ').ok_or("swipe takes a key and dx")?;
        let dx: f32 = dx.trim().parse().map_err(|_| "swipe's dx is points")?;
        let (x, y) = self.centre(key)?;
        self.rt.settle_all();
        self.rt.touch(1, TouchPhase::Started, x, y, 0.0);
        for n in 1..=6 {
            let at = x + dx * n as f32 / 6.0;
            self.rt.touch(1, TouchPhase::Moved, at, y, 0.05 * n as f64);
            self.rt.frame(0.05);
        }
        self.rt.touch(1, TouchPhase::Ended, x + dx, y, 0.35);
        self.rt.frame(0.0);
        self.rt.settle_all();
        self.frames(SETTLE);
        Ok(Map::new())
    }

    /// `type <key> <text>`: taps the element, then sends each character as a key; `\n` is
    /// Return.
    fn type_text(&mut self, rest: &str) -> Reply {
        let (key, text) = rest.split_once(' ').ok_or("type takes a key and text")?;
        let (x, y) = self.centre(key)?;
        self.tap_at(x, y);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let key = if c == '\\' && chars.peek() == Some(&'n') {
                chars.next();
                Key::Enter
            } else {
                Key::Text(c.to_string())
            };
            self.rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            self.rt.frame(FRAME);
        }
        self.frames(SETTLE);
        Ok(Map::new())
    }

    /// `back`: the iPhone's and iPad's edge swipe, the Mac's Escape; an error when there is
    /// nothing to go back to.
    fn back(&mut self) -> Reply {
        if self.touch() {
            let depth = crate::ui_tests::read(&mut self.rt, State::depth);
            if depth <= 1 {
                return Err("nothing to go back to".into());
            }
            let y = self.size.1 / 2.0;
            self.rt.settle_all();
            self.rt.touch(1, TouchPhase::Started, 5.0, y, 0.0);
            self.rt.touch(1, TouchPhase::Moved, 105.0, y, 0.4);
            self.rt.frame(0.4);
            self.rt.touch(1, TouchPhase::Moved, 205.0, y, 0.8);
            self.rt.frame(0.4);
            self.rt.touch(1, TouchPhase::Ended, 205.0, y, 1.0);
            self.rt.frame(0.2);
        } else {
            let before = self.keys();
            self.rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            self.frames(SETTLE);
            if self.keys() == before {
                return Err("nothing to go back to: Escape changed nothing".into());
            }
        }
        self.frames(SETTLE);
        Ok(Map::new())
    }

    fn keys(&self) -> Vec<String> {
        self.visible().into_iter().filter_map(|e| e.key).collect()
    }

    /// `shot <name>`: the screen as drawn now, as `<shots>/<name>.png`.
    fn shot(&mut self, name: &str) -> Reply {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || !name.chars().all(plain) {
            return Err("a shot's name is letters, digits, - and _".into());
        }
        let path = crate::shots::write(&mut self.rt, &self.shots, name);
        Ok(fields(json!({ "path": path })))
    }

    /// `store <step>`: changes the store while the app runs, as `live_tests` does. The app sees
    /// it on its next read (Home reads every 10 s: `frames 620`).
    fn store(&mut self, rest: &str) -> Reply {
        let (step, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let args = args.trim();
        let need = |what: &str| -> Result<(), String> {
            match args.is_empty() {
                true => Err(format!("store {step} takes {what}")),
                false => Ok(()),
            }
        };
        let live = &self.live;
        let id = match step {
            "work" => {
                need("a channel's name")?;
                return Ok(fields(json!({ "slug": live.work(args) })));
            }
            "thread" => {
                let (slug, text) = args
                    .split_once(' ')
                    .ok_or("store thread takes a slug and text")?;
                live.thread(slug, text.trim())
            }
            "ask" => {
                need("a title")?;
                live.ask(args)
            }
            "card" => {
                need("a title")?;
                live.ask_card(args)
            }
            "note" => {
                let (id, text) = args
                    .split_once(' ')
                    .ok_or("store note takes a thread id and text")?;
                let id = id.parse().map_err(|_| "a thread id is a number")?;
                live.note(id, text.trim())
            }
            "dm" => {
                need("text")?;
                live.post(&["--to", "owner", "--kind", "post", "--text", args])
            }
            "permission" => {
                // A command of more than four lines, or 2,000 bytes, shows "Show all".
                let command = match args {
                    "" => "git push origin v1.2".to_string(),
                    _ => args.replace("\\n", "\n"),
                };
                let mut asker = live.ask_permission(&command);
                let (thread, request) = live.waiting_permission(&mut asker);
                self.askers.push(asker);
                return Ok(fields(json!({ "thread": thread, "request": request })));
            }
            _ => {
                return Err("store takes work, thread, ask, card, note, dm or permission".into());
            }
        };
        Ok(fields(json!({ "id": id })))
    }
}

/// What an element is called: its accessible name, else its label, else its text.
fn label(e: &ElementInfo) -> Option<String> {
    [&e.accessible_name, &e.label, &e.text]
        .into_iter()
        .flatten()
        .find(|t| !t.is_empty())
        .cloned()
}

fn fields(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => unreachable!("fields are an object"),
    }
}

fn said(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "no message".into())
}

/// Reads commands from `input` until it ends, answering each with one JSON line on `out`.
pub(crate) fn drive(driver: &mut Driver, input: impl BufRead, out: &mut impl Write) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        let reply = driver.line(&line);
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

/// The driver on stdin and stdout (`app/AGENTS.md`, QA driver). `QA_SHOTS` names the directory
/// `shot` writes to, else `<temp>/yard-qa-shots`.
#[test]
#[ignore = "the QA driver: reads commands from stdin (app/AGENTS.md, QA driver)"]
fn drive_from_stdin() {
    let shots = std::env::var_os("QA_SHOTS")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("yard-qa-shots"));
    let mut driver = Driver::start(shots);
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", json!({ "ok": true, "ready": true })).unwrap();
    out.flush().unwrap();
    drive(&mut driver, std::io::stdin().lock(), &mut out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyed(reply: &Value, key: &str) -> bool {
        reply["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == key)
    }

    fn labelled(reply: &Value, words: &str) -> bool {
        reply["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["label"].as_str().is_some_and(|l| l.contains(words)))
    }

    /// Sends `frames 30` and `elements` until `done` holds of the elements, as an agent waits on
    /// a read: the last `elements` reply.
    fn wait(d: &mut Driver, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..40 {
            assert_eq!(d.line("frames 30")["ok"], true);
            let reply = d.line("elements");
            if done(&reply) {
                return reply;
            }
        }
        panic!("{what} never showed: {}", d.line("elements"));
    }

    fn ok(d: &mut Driver, line: &str) -> Value {
        let reply = d.line(line);
        assert_eq!(reply["ok"], true, "{line}: {reply}");
        reply
    }

    /// The flow "a channel and a thread" of `app/qa/flows.md`, end to end through the driver's
    /// own lines: the store changed under the app, the channel and its thread opened by taps,
    /// a PNG written, and Back walked to Home and refused there.
    #[test]
    fn the_driver_walks_a_channel_to_a_thread_and_back_and_writes_a_png() {
        let dir = std::env::temp_dir().join(format!("yard-qa-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut d = Driver::start(dir.clone());

        let slug = ok(&mut d, "store work QA walk")["slug"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = ok(&mut d, &format!("store thread {slug} Does the walk pass?"))["id"]
            .as_u64()
            .unwrap();
        assert_eq!(ok(&mut d, "size iphone")["w"], 390.0);
        let channel = format!("channel-{slug}");
        wait(&mut d, "the channel on Home", |r| keyed(r, &channel));

        // Each element listed is visible, with a non-zero rect inside the window.
        let listed = ok(&mut d, "elements");
        for e in listed["elements"].as_array().unwrap() {
            let r: Vec<f64> = serde_json::from_value(e["rect"].clone()).unwrap();
            assert!(r[2] > 0.0 && r[3] > 0.0, "{e}");
            assert!(r[0] < 390.0 && r[1] < 844.0 && r[0] + r[2] > 0.0 && r[1] + r[3] > 0.0);
        }

        ok(&mut d, &format!("tap {channel}"));
        let entry = format!("entry-{id}");
        wait(&mut d, "the thread in its channel", |r| keyed(r, &entry));
        ok(&mut d, &format!("tap {entry}"));
        wait(&mut d, "the thread's post", |r| {
            labelled(r, "Does the walk pass?") && !keyed(r, &entry)
        });

        let path = ok(&mut d, "shot walk-thread")["path"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(PathBuf::from(&path), dir.join("walk-thread.png"));
        let png = image::open(&path).expect("a PNG that decodes").to_rgba8();
        assert_eq!(
            png.width(),
            780,
            "the iPhone's 390 points at the headless scale of 2"
        );

        ok(&mut d, "back");
        wait(&mut d, "the channel again", |r| keyed(r, &entry));
        ok(&mut d, "back");
        wait(&mut d, "Home again", |r| keyed(r, &channel));
        let refused = d.line("back");
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["error"], "nothing to go back to");

        // Errors are replies, not ends: a missing key, a bad line, then a command that works.
        assert_eq!(d.line("tap no-such-key")["ok"], false);
        assert_eq!(d.line("fly away")["ok"], false);
        assert_eq!(d.line("shot ../out")["ok"], false);
        ok(&mut d, "tap 195 400");

        // The narrow iPhone is laid out as an iPhone: its tab bar shows.
        assert_eq!(ok(&mut d, "size narrow")["w"], 320.0);
        let shown = ok(&mut d, "elements")["elements"].to_string();
        assert!(shown.contains("bar-home"), "{shown}");

        // Through the line protocol: one JSON line a command.
        let mut out = Vec::new();
        drive(&mut d, &b"frames 2\nsize mac\nbogus\n"[..], &mut out);
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], json!({ "ok": true }));
        assert_eq!(lines[1]["w"], 1100.0);
        assert_eq!(lines[2]["ok"], false);
        assert!(lines[2]["error"].as_str().unwrap().contains("bogus"));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
