//! System (app.md, tickets 7 and 12): the page as console-api.md's "System" draws it (drawn in
//! `system_page.rs`, its head's ⋯ menu and Pause sheet in `pause.rs`). The answers recorded for
//! the owner are not on System: their confirm cards are in Settings (`answers.rs`).

use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, Kit};

use super::{Device, Screen, State, system_page};
use crate::client::picture::WriteError;
use crate::client::system as client;

pub struct System {
    pub(super) origin: String,
    pub(super) read: Read,
    /// When the last read that landed was asked for.
    pub(super) at: i64,
    /// `yardd` has not answered since this time: the page keeps its last read and draws it as
    /// not answering.
    pub(super) failed_at: Option<i64>,
    /// The list Work shows.
    pub(super) list: List,
    /// The head's ⋯ menu is open.
    pub(super) menu: bool,
    /// The Pause sheet is open, with its "Why (optional)" field.
    pub(super) pause: Option<TextEdit>,
    /// Resume was refused until confirmed: the console's reasons.
    pub(super) resume: Option<Vec<String>>,
    /// A pause or resume is on its way.
    pub(super) acting: bool,
    /// Counts the pauses and resumes pressed on this screen; an answer to an older one is not
    /// this screen's to act on.
    pub(super) write: u64,
    /// Why the last pause or resume was not taken.
    pub(super) note: Option<String>,
    /// A section of the page a Needs attention row opened: scroll to it, by key.
    pub(super) to_section: Option<&'static str>,
    /// A pause (true) or resume (false) that got no reply: the next read says whether the console
    /// took it.
    pub(super) unanswered: Option<bool>,
    /// Counts the reads; only the newest one lands.
    seq: u64,
    /// The newest read has not landed.
    reading: bool,
}

pub enum Read {
    Loading,
    Ready(Box<client::System>),
    /// No read has landed since System opened.
    Failed,
}

/// Work's lists (console-api.md, System, Work).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    Running,
    Parked,
    Waiting,
}

/// The open System, for a layer drawn over it.
pub(super) fn shown(st: &State) -> Option<&System> {
    st.open().find_map(|s| match s {
        Screen::System(s) => Some(s),
        _ => None,
    })
}

impl System {
    /// A read is under way.
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.reading
    }
}

pub(super) fn find(st: &mut State) -> Option<&mut System> {
    find_with_id(st).map(|(_, s)| s)
}

/// The open System and the id of its screen.
pub(super) fn find_with_id(st: &mut State) -> Option<(u64, &mut System)> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(i, s)| match s {
            Screen::System(s) => Some((*i, s)),
            _ => None,
        })
}

/// Opens System as a place picked on Home, and reads it.
pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    super::open_place(
        st,
        Screen::System(System {
            origin,
            read: Read::Loading,
            at: 0,
            failed_at: None,
            list: List::Running,
            menu: false,
            pause: None,
            resume: None,
            acting: false,
            write: 0,
            note: None,
            to_section: None,
            unanswered: None,
            seq: 0,
            reading: false,
        }),
    );
    refresh(st);
}

/// Runs each frame: scrolls System to the section a Needs attention row opened, once drawn.
pub(super) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Screen::System(s) = st.top_mut() else { return false };
    if !matches!(s.read, Read::Ready(_)) {
        return false;
    }
    let Some(key) = s.to_section.take() else { return false };
    tx.scroll_center_in_instant("system-list", key.to_owned());
    true
}

pub fn refresh(st: &mut State) {
    let now = (st.device.now)();
    let Some(s) = find(st) else { return };
    s.seq += 1;
    s.reading = true;
    let (origin, seq) = (s.origin.clone(), s.seq);
    let work = move |fetch: &dyn crate::client::Fetch| client::get(fetch, &origin);
    let started = super::run(st, work, move |st, answer, _| landed(st, seq, now, answer.ok()));
    if !started {
        landed(st, seq, now, None);
    }
}

/// The read on the page's schedule while System is open (console-api.md, Refresh): what Home
/// reads each time it is due. It waits while the last read has not landed. Returns whether a
/// read started.
pub(super) fn tick(st: &mut State) -> bool {
    match find(st) {
        Some(s) if !s.reading => {
            refresh(st);
            true
        }
        _ => false,
    }
}

/// Read `seq`, asked for at `at`, came back, or `None` for none. A read that fails after one that
/// landed keeps what is drawn, as of when it was read, and marks `yardd` not answering since the
/// first read that failed.
fn landed(st: &mut State, seq: u64, at: i64, answer: Option<client::System>) {
    let Some(s) = find(st) else { return };
    if s.seq != seq {
        return;
    }
    s.reading = false;
    let unanswered = s.unanswered.take();
    match answer {
        Some(sys) => {
            // A pause or resume that got no reply: the read says whether it took effect. If it
            // did, the sheet has done its work; if not, the owner may press it again.
            if let Some(wants_paused) = unanswered {
                if system_page::paused(&sys) == wants_paused {
                    s.pause = None;
                    s.resume = None;
                    s.note = None;
                } else {
                    s.note = Some(WriteError::NoAnswer.line());
                }
            }
            s.at = at;
            s.failed_at = None;
            s.read = Read::Ready(Box::new(sys));
        }
        None => {
            // The read that was to say whether a pause or resume was taken failed: it is still
            // not known, so it keeps checking with the next read.
            s.unanswered = unanswered;
            if matches!(s.read, Read::Ready(_)) {
                s.failed_at.get_or_insert(at);
            } else {
                s.read = Read::Failed;
            }
        }
    }
}

/// The head: Back, "System" and the state in one word, and the ⋯ menu that holds "Pause Yard…".
fn head(s: &System, k: &Kit, back: bool) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y().flex_wrap();
    if back {
        bar = bar.child(
            super::icons::back(k),
        );
    }
    bar = bar.child(text("System").font(k.ty.body_medium).color(k.c.text_base));
    if let Read::Ready(sys) = &s.read {
        let word = system_page::word(sys, s.failed_at.is_some());
        bar = bar.child(text(word).font(k.ty.ui).color(k.c.text_muted).key("system-word"));
    }
    bar = bar.child(rune::el().grow(1.0));
    if matches!(s.read, Read::Ready(_)) {
        bar = bar.child(super::pause::trigger(s, k));
    }
    bar
}

/// The widest the page draws, in points.
pub(super) const MOST_WIDE: f32 = 860.0;

pub fn view(s: &System, k: &Kit, back: bool, device: &Device) -> El {
    let mut body = col().w_full().max_w(MOST_WIDE).px(16.0).pb(16.0).gap(16.0);
    match &s.read {
        Read::Loading => body = body.child(text("Loading").font(k.ty.ui).color(k.c.text_muted)),
        Read::Failed => {
            body = body.child(
                col()
                    .gap(8.0)
                    .child(text("Could not read System").font(k.ty.ui).color(k.c.text_base).key("system-error"))
                    .child(row().child(Button::new("Try again").on_press(refresh).build(k).key("system-try-again"))),
            )
        }
        Read::Ready(sys) => {
            body = body.children(system_page::page(s, sys, &s.origin, device, k));
        }
    }
    col().key("system").w_full().h_full().child(head(s, k, back)).child(
        col()
            .key("system-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(row().w_full().child(rune::el().grow(1.0)).child(body).child(rune::el().grow(1.0))),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::Fake;
    use crate::fixtures::system::SYSTEM;
    use serde_json::{Value, json};
    use crate::ui_tests::{KEPT, PHONE, WIDE, has, home_settled, kept, runtime, texts, until};

    fn settled(st: &State) -> bool {
        match st.top() {
            Screen::System(s) => !matches!(s.read, Read::Loading),
            _ => false,
        }
    }

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> rune::Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn shows(rt: &rune::Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    #[test]
    fn system_does_not_draw_answers_recorded_for_you() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        assert!(!has(&rt, "system-answers") && !has(&rt, "confirm-D-131-1"), "System draws the answers");
        assert!(!shows(&rt, "Answers recorded for you"));
    }

    #[test]
    fn machines_with_18_lanes_and_14_waiting_overlap_no_other_frame() {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        system["hosts"][0]["lanes"] = json!(18);
        system["hosts"][0]["lanes_busy"] = json!(18);
        system["hosts"][0]["waiting"]["lanes"] = json!(14);
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        // A frame is inside another or apart from it; one that straddles an edge overprints.
        let inside = |a: [f32; 4], b: [f32; 4]| {
            a[0] >= b[0] - 0.5
                && a[1] >= b[1] - 0.5
                && a[0] + a[2] <= b[0] + b[2] + 0.5
                && a[1] + a[3] <= b[1] + b[3] + 0.5
        };
        let apart = |a: [f32; 4], b: [f32; 4]| {
            a[0] + a[2] <= b[0] + 0.5
                || b[0] + b[2] <= a[0] + 0.5
                || a[1] + a[3] <= b[1] + 0.5
                || b[1] + b[3] <= a[1] + 0.5
        };
        for size in [WIDE, PHONE] {
            let mut rt = home(&fake, size);
            rt.update(|st, _| open(st));
            until(&mut rt, settled);
            let all = rt.elements();
            let section = all
                .iter()
                .find(|e| e.key.as_deref() == Some("system-machines"))
                .expect("the Machines section")
                .rect;
            let frames: Vec<(String, [f32; 4])> = all
                .iter()
                .filter(|e| !e.path.contains("home-bar"))
                .filter(|e| e.rect[2] > 0.0 && e.rect[3] > 0.0 && inside(e.rect, section) && e.rect != section)
                .map(|e| {
                    let name = e.key.clone().or_else(|| e.text.clone()).unwrap_or_else(|| e.path.clone());
                    (name, e.rect)
                })
                .collect();
            let waiting = frames.iter().filter(|(n, _)| n.contains("waiting")).count();
            assert_eq!(waiting, 1, "the +14 waiting text is drawn once at {size:?}");
            for key in ["machine-box", "machine-mac"] {
                assert!(frames.iter().any(|(n, _)| n == key), "{key} at {size:?}");
            }
            for (i, (na, a)) in frames.iter().enumerate() {
                for (nb, b) in frames.iter().skip(i + 1) {
                    let ok = apart(*a, *b) || apart(*b, *a) || inside(*a, *b) || inside(*b, *a);
                    assert!(ok, "{na} {a:?} overprints {nb} {b:?} at {size:?}");
                }
            }
        }
    }
}
