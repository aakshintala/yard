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

/// The frames a scroll is drawn for, so its glide has ended before the reply.
const GLIDE: usize = 40;

/// The most frames one `frames` command draws: `frames 620` is the longest wait a flow needs.
const MAX_FRAMES: usize = 1200;

/// The scroll steps `scroll-to` takes before it gives up.
const SCROLL_STEPS: usize = 12;

type Reply = Result<Map<String, Value>, String>;

/// The app on a live `yardd`, and what the store steps started.
pub(crate) struct Driver {
    live: Live,
    rt: Runtime<State>,
    size: (f32, f32),
    shots: PathBuf,
    sent: usize,
}

impl Driver {
    /// Starts `yardd` on a store of its own and the app on it at the iPhone's size. `shot`
    /// writes its PNGs to `shots`.
    pub(crate) fn start(shots: PathBuf) -> Driver {
        // The name only reaches the panic if the store cannot start: each store's folder is
        // numbered by `Live`, so two drivers in one process (the tests) never share one.
        let name = shots
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let live = Live::start(&format!("qa-{name}"));
        let rt = live.app(PHONE);
        Driver {
            live,
            rt,
            size: PHONE,
            shots,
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
            "scroll" => self.scroll(rest),
            "scroll-to" => self.scroll_to(rest),
            "type" => self.type_text(rest),
            "back" => self.back(),
            "frames" => {
                let n: usize = rest.parse().map_err(|_| "frames takes a count")?;
                if n > MAX_FRAMES {
                    return Err(format!("frames takes at most {MAX_FRAMES}"));
                }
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
    /// Home. `narrow` is the narrowest iPhone the app supports, laid out as on iPhone. `ipad` is
    /// drawn as a real iPad is: the device is the iOS one (`device.phone`), at the iPad's size.
    fn resize(&mut self, rest: &str) -> Reply {
        let (size, phone) = match rest {
            "iphone" => (PHONE, true),
            "narrow" => (NARROW, true),
            "ipad" => (IPAD, true),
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

    /// Draws `n` frames, each a frame's time apart. A read off the UI thread lands on whichever
    /// frame it is ready by; the caller waits on what it reads, not on the clock.
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.rt.frame(FRAME);
        }
    }

    /// The part of `e` that shows: what its ancestors' clips leave of it (a scrolled list's
    /// edge, a pane's), inside the window. Empty when it is all cut off.
    fn part(&self, e: &ElementInfo) -> [f32; 4] {
        let [vx, vy, vw, vh] = e.visible;
        let (w, h) = self.size;
        let (x0, y0) = (vx.max(0.0), vy.max(0.0));
        let (x1, y1) = ((vx + vw).min(w), (vy + vh).min(h));
        [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
    }

    /// Each element drawn now that has a key or a label, visible and with a non-zero rect
    /// (D-943-2): not leaving, not faded out, and with some part showing inside the window and
    /// every clip above it.
    fn visible(&self) -> Vec<ElementInfo> {
        self.shown()
            .into_iter()
            .filter(|e| e.key.is_some() || label(e).is_some())
            .collect()
    }

    /// Every element that shows, named or not.
    fn shown(&self) -> Vec<ElementInfo> {
        self.rt
            .elements()
            .into_iter()
            .filter(|e| {
                let [_, _, pw, ph] = self.part(e);
                !e.exiting
                    && e.rect[2] > 0.0
                    && e.rect[3] > 0.0
                    && e.opacity * e.layer_opacity > 0.0
                    && pw > 0.0
                    && ph > 0.0
            })
            .collect()
    }

    fn elements(&self) -> Vec<Value> {
        self.visible()
            .iter()
            .map(|e| json!({ "key": e.key, "label": label(e), "rect": e.rect }))
            .collect()
    }

    /// The centre of the part showing of the visible element keyed `key`.
    fn centre(&self, key: &str) -> Result<(f32, f32), String> {
        let found = self
            .visible()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key));
        let found = found.ok_or_else(|| format!("no visible element {key:?}"))?;
        let [x, y, w, h] = self.part(&found);
        Ok((x + w / 2.0, y + h / 2.0))
    }

    /// The showing text input that is the element keyed `key`, or the only one inside it. A
    /// field's own parts that are inputs too (a text area's inner one) are not counted apart.
    fn field(&self, key: &str) -> Option<ElementInfo> {
        let shown = self.shown();
        let named = shown.iter().find(|e| e.key.as_deref() == Some(key))?;
        let inputs: Vec<&ElementInfo> = shown
            .iter()
            .filter(|e| is_input(e) && within(e, named))
            .collect();
        let mut outer = inputs
            .iter()
            .filter(|e| !inputs.iter().any(|o| o.path != e.path && within(e, o)));
        let first = outer.next()?;
        outer.next().is_none().then(|| (*first).clone())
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
        Ok(fields(json!({ "at": [x, y] })))
    }

    /// Scrolls the scrollable `view` at its centre by `dy` points, positive down, as a wheel
    /// does, and draws the glide out.
    fn wheel(&mut self, view: &ElementInfo, dy: f32) {
        let [x, y, w, h] = self.part(view);
        self.rt.settle_all();
        // The wheel's delta is the content's: positive moves it down, the view up.
        self.rt.wheel(x + w / 2.0, y + h / 2.0, -dy);
        self.frames(GLIDE);
    }

    /// `scroll <key> <dy>`: scrolls the scrollable element `key`, or the innermost scrollable
    /// under it, by `dy` points, positive down.
    fn scroll(&mut self, rest: &str) -> Reply {
        let (key, dy) = rest.split_once(' ').ok_or("scroll takes a key and dy")?;
        let dy: f32 = dy.trim().parse().map_err(|_| "scroll's dy is points")?;
        let (cx, cy) = self.centre(key)?;
        let under: Vec<ElementInfo> = self
            .shown()
            .into_iter()
            .filter(|e| e.scroll_axes[1])
            .filter(|e| {
                let [x, y, w, h] = self.part(e);
                cx >= x && cx <= x + w && cy >= y && cy <= y + h
            })
            .collect();
        let own = under.iter().find(|e| e.key.as_deref() == Some(key));
        let view = own
            .or_else(|| {
                under
                    .iter()
                    .min_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))
            })
            .cloned()
            .ok_or_else(|| format!("no scrollable under {key:?}"))?;
        self.wheel(&view, dy);
        let [x, y, w, h] = self.part(&view);
        Ok(fields(json!({ "at": [x + w / 2.0, y + h / 2.0] })))
    }

    /// `scroll-to <key>`: scrolls the nearest scrollable holding `key` until it is fully
    /// visible; "not found" when none holds it.
    fn scroll_to(&mut self, key: &str) -> Reply {
        if key.is_empty() {
            return Err("scroll-to takes a key".into());
        }
        for _ in 0..SCROLL_STEPS {
            let all = self.rt.elements();
            let target = all
                .iter()
                .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
                .ok_or("not found")?;
            let mut up = target.parent;
            let view = loop {
                let Some(at) = up else {
                    return Err("not found".into());
                };
                if all[at].scroll_axes[1] && !all[at].exiting {
                    break &all[at];
                }
                up = all[at].parent;
            };
            let [_, ty, _, th] = target.rect;
            let [_, vy, _, vh] = self.part(view);
            let (top, bottom) = (vy, vy + vh);
            if ty >= top && ty + th <= bottom {
                let [px, py, pw, ph] = self.part(target);
                return Ok(fields(json!({ "at": [px + pw / 2.0, py + ph / 2.0] })));
            }
            let dy = if ty < top { ty - top } else { ty + th - bottom };
            let view = view.clone();
            self.wheel(&view, dy);
        }
        Err(format!("{key:?} did not come fully into view"))
    }

    /// `type <key> <text>`: puts the cursor in the field `key` names, then sends each character
    /// as a key; `\n` is Return. The field is the text input keyed `key`, or the only one inside
    /// it; with neither, `key` is tapped, to open a field. A field that has focus already is not
    /// tapped, so the cursor stays where it is. Refused when no text input then has focus.
    fn type_text(&mut self, rest: &str) -> Reply {
        let (key, text) = rest.split_once(' ').ok_or("type takes a key and text")?;
        let (mut x, mut y) = self.centre(key)?;
        let field = self.field(key);
        if let Some(field) = &field {
            let [fx, fy, w, h] = self.part(field);
            (x, y) = (fx + w / 2.0, fy + h / 2.0);
        }
        let focused = field.as_ref().is_some_and(|f| {
            let shown = self.shown();
            shown.iter().any(|e| e.focused && within(e, f))
        });
        if !focused {
            self.tap_at(x, y);
        }
        if !self.shown().iter().any(|e| is_input(e) && e.focused) {
            return Err(format!("no text field took the focus from {key:?}"));
        }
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
        Ok(fields(json!({ "at": [x, y] })))
    }

    /// `back`: an open sheet or dialog closes first; else the iPhone's and iPad's edge swipe, the Mac's Escape; an error when there is
    /// nothing to go back to.
    fn back(&mut self) -> Reply {
        if self.shown().iter().any(|e| e.role == "dialog") {
            // A sheet or dialog is open: back closes it and leaves the screens behind it.
            self.rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            self.frames(SETTLE);
            if self.shown().iter().any(|e| e.role == "dialog") {
                return Err("the sheet did not close".into());
            }
            return Ok(Map::new());
        }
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
            _ => {
                return Err("store takes work, thread, ask, card, note or dm".into());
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

/// Whether `e` is `holder` or inside it.
fn within(e: &ElementInfo, holder: &ElementInfo) -> bool {
    e.path
        .strip_prefix(holder.path.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether `e` takes typed text, by the role Rune's element listing gives a text field.
fn is_input(e: &ElementInfo) -> bool {
    matches!(e.role, "textbox" | "searchbox" | "combobox")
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

    #[test]
    fn size_ipad_uses_ios_device_and_mac_does_not() {
        let dir = std::env::temp_dir().join(format!("yard-qa-device-{}", std::process::id()));
        let mut d = Driver::start(dir);
        ok(&mut d, "size mac");
        assert!(
            !crate::ui_tests::read(&mut d.rt, |st| st.device.phone),
            "size mac must use the Mac device"
        );
        ok(&mut d, "size ipad");
        assert!(d.touch(), "size ipad must still answer touch");
        assert!(
            crate::ui_tests::read(&mut d.rt, |st| st.device.phone),
            "size ipad must use the iOS device, as a real iPad does"
        );
    }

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
    /// a read: the last `elements` reply. A read lands off the UI thread, so each try waits for
    /// it, up to 30 s.
    fn wait(d: &mut Driver, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(30) {
            assert_eq!(d.line("frames 30")["ok"], true);
            let reply = d.line("elements");
            if done(&reply) {
                return reply;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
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
        ok(&mut d, &format!("swipe {entry} 100"));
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

    #[test]
    fn scroll_and_scroll_to_reach_a_row_below_the_fold_and_clipped_rows_are_not_listed() {
        let dir = std::env::temp_dir().join(format!("yard-qa-scroll-{}", std::process::id()));
        let mut d = Driver::start(dir);
        ok(&mut d, "size narrow");
        wait(&mut d, "Home's gear", |r| keyed(r, "home-settings"));
        ok(&mut d, "tap home-settings");
        let first = wait(&mut d, "Settings read", |r| {
            keyed(r, "settings-list") && !labelled(r, "Reading")
        });

        // Nothing listed lies outside the list that clips it, whatever the window shows.
        let list: Vec<f64> = serde_json::from_value(
            first["elements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["key"] == "settings-list")
                .unwrap()["rect"]
                .clone(),
        )
        .unwrap();
        let listed = |r: &Value, key: &str| keyed(r, key);
        assert!(
            !listed(&first, "settings-restart-workers"),
            "the last row is below the fold"
        );
        let before = ok(&mut d, "scroll-to settings-restart-workers");
        assert!(before["at"].is_array());
        let after = ok(&mut d, "elements");
        assert!(listed(&after, "settings-restart-workers"));
        for e in after["elements"].as_array().unwrap() {
            if e["key"] == "settings-restart-workers" {
                let r: Vec<f64> = serde_json::from_value(e["rect"].clone()).unwrap();
                assert!(
                    r[1] >= list[1] && r[1] + r[3] <= list[1] + list[3] + 0.5,
                    "{e}"
                );
            }
        }

        // Rows scrolled out above the list's top are clipped, though inside the window: none is
        // listed.
        for e in after["elements"].as_array().unwrap() {
            let key = e["key"].as_str().unwrap_or("");
            let row = key.starts_with("settings-")
                && ![
                    "settings-list",
                    "settings-foot",
                    "settings-foot-hold",
                    "settings-version",
                    "settings-yardd",
                ]
                .contains(&key)
                && !["settings-origin", "settings-address"].contains(&key);
            if row {
                let r: Vec<f64> = serde_json::from_value(e["rect"].clone()).unwrap();
                assert!(
                    r[1] + r[3] > list[1] && r[1] < list[1] + list[3],
                    "{e} is clipped"
                );
            }
        }

        // `scroll` goes up with a negative dy and the top row comes back.
        ok(&mut d, "scroll settings-list -4000");
        let top = ok(&mut d, "elements");
        assert!(!listed(&top, "settings-restart-workers"));
        let down = ok(&mut d, "scroll settings-list 120");
        assert!(down["at"].is_array());
        assert!(ok(&mut d, "elements")["elements"].as_array().unwrap().len() > 1);

        assert_eq!(d.line("scroll-to no-such-key")["error"], "not found");
        assert_eq!(d.line("scroll-to back")["error"], "not found");
        assert_eq!(d.line("scroll nothing 10")["ok"], false);
    }

    #[test]
    fn typing_twice_into_the_reply_box_keeps_both() {
        let dir = std::env::temp_dir().join(format!("yard-qa-type-{}", std::process::id()));
        let mut d = Driver::start(dir);
        let slug = ok(&mut d, "store work QA type")["slug"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = ok(&mut d, &format!("store thread {slug} A thread"))["id"]
            .as_u64()
            .unwrap();
        let channel = format!("channel-{slug}");
        wait(&mut d, "the channel on Home", |r| keyed(r, &channel));
        ok(&mut d, &format!("tap {channel}"));
        let entry = format!("entry-{id}");
        wait(&mut d, "the thread's entry", |r| keyed(r, &entry));
        ok(&mut d, &format!("swipe {entry} 100"));
        wait(&mut d, "the thread", |r| keyed(r, "reply-box"));
        let draft = |d: &mut Driver| {
            crate::ui_tests::read(&mut d.rt, |st| match st.top() {
                crate::ui::Screen::Thread(t) => t.draft.text.clone(),
                _ => panic!("not on the thread"),
            })
        };
        // Once the box is open, each key, and each change of key, adds to the draft.
        let mut typed = String::new();
        for (key, text) in [
            ("reply-box", "one"),
            ("reply-box", "two"),
            ("reply", "three"),
            ("reply", "four"),
            ("reply-box", "five"),
        ] {
            ok(&mut d, &format!("type {key} {text}"));
            typed.push_str(text);
            assert_eq!(draft(&mut d), typed, "after type {key} {text}");
            let open = ok(&mut d, "elements");
            assert!(keyed(&open, "phone-controls"), "{open}");
        }
    }

    #[test]
    fn typing_reopens_a_closed_box_and_is_refused_where_there_is_no_field() {
        let dir = std::env::temp_dir().join(format!("yard-qa-field-{}", std::process::id()));
        let mut d = Driver::start(dir);
        let slug = ok(&mut d, "store work QA field")["slug"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = ok(&mut d, &format!("store thread {slug} A thread"))["id"]
            .as_u64()
            .unwrap();
        let channel = format!("channel-{slug}");
        wait(&mut d, "the channel on Home", |r| keyed(r, &channel));
        let none = d.line("type bar-recent lost");
        assert_eq!(none["ok"], false);
        assert!(
            none["error"].as_str().unwrap().contains("no text field"),
            "{none}"
        );
        ok(&mut d, "back");
        ok(&mut d, &format!("tap {channel}"));
        let entry = format!("entry-{id}");
        wait(&mut d, "the thread's entry", |r| keyed(r, &entry));
        ok(&mut d, &format!("swipe {entry} 100"));
        wait(&mut d, "the thread", |r| keyed(r, "reply-box"));
        ok(&mut d, "type reply one");
        // A tap on the list closes the box, which then shows the draft in place of the field.
        ok(&mut d, "tap 195 200");
        let closed = ok(&mut d, "elements");
        assert!(!keyed(&closed, "phone-controls"), "{closed}");
        ok(&mut d, "type reply-box two");
        let draft = crate::ui_tests::read(&mut d.rt, |st| match st.top() {
            crate::ui::Screen::Thread(t) => t.draft.text.clone(),
            _ => panic!("not on the thread"),
        });
        assert_eq!(draft, "onetwo");
    }

    #[test]
    fn back_closes_a_sheet_first() {
        let dir = std::env::temp_dir().join(format!("yard-qa-back-{}", std::process::id()));
        let mut d = Driver::start(dir);
        let slug = ok(&mut d, "store work QA sheet")["slug"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = ok(&mut d, &format!("store thread {slug} A thread"))["id"]
            .as_u64()
            .unwrap();
        let channel = format!("channel-{slug}");
        wait(&mut d, "the channel on Home", |r| keyed(r, &channel));
        ok(&mut d, &format!("tap {channel}"));
        let entry = format!("entry-{id}");
        wait(&mut d, "the thread's entry", |r| keyed(r, &entry));
        ok(&mut d, &format!("swipe {entry} 100"));
        wait(&mut d, "the thread", |r| keyed(r, "thread-more"));
        let typed = ok(&mut d, "type reply-box hi");
        assert!(typed["at"].is_array());
        ok(&mut d, "tap thread-more");
        wait(&mut d, "the sheet", |r| labelled(r, "Rename"));
        // Back closes the sheet and stays in the thread.
        ok(&mut d, "back");
        let after = ok(&mut d, "elements");
        assert!(
            !labelled(&after, "Rename") && keyed(&after, "thread-more"),
            "{after}"
        );
        assert_eq!(d.line("frames 1201")["ok"], false);
        assert_eq!(d.line("frames 18446744073709551615")["ok"], false);
    }
}
