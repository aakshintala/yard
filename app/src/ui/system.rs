//! System (app.md, tickets 7 and 12): its reads and its head, the page as console-api.md's
//! "System" draws it (tabs in `system_tabs.rs`, their content in `system_page.rs`, the head's ⋯
//! menu and Pause sheet in `pause.rs`). The answers recorded for the owner are not on System:
//! their confirm cards are in Settings (`answers.rs`).

use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, Kit};

use super::{Device, Screen, State, reports, system_page, system_tabs, tabbed};
use crate::client::picture::WriteError;
use crate::client::rounds::Rounds;
use crate::client::system as client;

pub(crate) struct System {
    pub(super) origin: String,
    pub(super) read: Read,
    /// When the last read that landed was asked for.
    pub(super) at: i64,
    /// `yardd` has not answered since this time: the page keeps its last read and draws it as
    /// not answering.
    pub(super) failed_at: Option<i64>,
    /// Consecutive failed reads, and the first failure's time before it is shown.
    fails: u32,
    first_failure: Option<i64>,
    /// A retry has its own deadline, independent of Home's polling.
    retry_due: Option<f64>,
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
    /// The open tab and fold, as the app keeps them.
    pub(super) kept: system_tabs::Kept,
    /// What the Reports tab has read, while it is the open tab.
    pub(super) reports: Option<reports::Reports>,
    /// The check times' rows that are open, by repo and machine.
    pub(super) checks_rows: Vec<(String, String)>,
    /// What the tabbed page last measured.
    pub(super) room: tabbed::Room,
    /// The last rounds report read (`GET /api/rounds`), drawn in Work's fold; none until one
    /// lands.
    pub(super) rounds: Option<Box<Rounds>>,
    /// When the report drawn was read.
    pub(super) rounds_at: i64,
    /// The newest read of the report failed.
    pub(super) rounds_failed: bool,
    /// "Blocked on a ticket" shows every row, not the first ten: the page's alone, never kept.
    pub(super) blocked_all: bool,
    /// Counts the reads; only the newest one lands.
    seq: u64,
    /// Counts the reads of the rounds report.
    rounds_seq: u64,
    /// The newest read whose report landed whole, and the newest whose report failed. A report
    /// is stale while the failure is the newer; an older report that comes late never replaces a
    /// newer one, and a failure never drops a report that is whole.
    rounds_ok: u64,
    pub(super) rounds_bad: u64,
    /// The newest read has not landed.
    reading: bool,
}

pub(crate) enum Read {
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

    /// The retry deadline, for checking polling against the frame clock.
    #[cfg(test)]
    pub(super) fn retry_due(&self) -> Option<f64> {
        self.retry_due
    }

    /// The newest read of the rounds report has landed, whole or failed, when there is one to
    /// wait for.
    #[cfg(test)]
    pub(super) fn rounds_landed(&self) -> bool {
        !self.kept.rounds_wanted() || self.rounds_ok.max(self.rounds_bad) >= self.rounds_seq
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
pub(crate) fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    // The last page read draws at once, as of its read, while this one is under way.
    let (at, read) = match st.last.system(&origin) {
        Some((at, sys)) => (at, Read::Ready(sys)),
        None => (0, Read::Loading),
    };
    let (rounds_at, rounds_failed, rounds) = match st.last.rounds(&origin) {
        Some((at, failed, report)) => (at, failed, Some(report)),
        None => (0, false, None),
    };
    let kept = st.system_kept;
    super::open_place(
        st,
        Screen::System(System {
            origin,
            read,
            at,
            failed_at: None,
            fails: 0,
            first_failure: None,
            retry_due: None,
            list: List::Running,
            menu: false,
            pause: None,
            resume: None,
            acting: false,
            write: 0,
            note: None,
            to_section: None,
            unanswered: None,
            kept,
            reports: None,
            checks_rows: Vec::new(),
            room: tabbed::Room::default(),
            rounds,
            rounds_at,
            rounds_failed,
            blocked_all: false,
            seq: 0,
            rounds_seq: 0,
            rounds_ok: 0,
            rounds_bad: 0,
            reading: false,
        }),
    );
    reports::start(st);
    refresh(st);
}

/// Runs each frame: opens the tab a Needs attention row or a link asked for, once drawn.
pub(super) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Screen::System(s) = st.top_mut() else {
        return false;
    };
    if !matches!(s.read, Read::Ready(_)) {
        return false;
    }
    let Some(key) = s.to_section.take() else {
        return false;
    };
    system_tabs::open_section(st, key, tx);
    true
}

pub(crate) fn refresh(st: &mut State) {
    read_system(st, true);
}

/// A retry reads only System, leaving Work's rounds report on its usual schedule.
fn read_system(st: &mut State, with_rounds: bool) {
    let now = (st.device.now)();
    let Some((id, s)) = find_with_id(st) else {
        return;
    };
    s.seq += 1;
    s.reading = true;
    s.retry_due = None;
    let (origin, seq) = (s.origin.clone(), s.seq);
    let serial = st.last.start_system();
    let requested = origin.clone();
    let work = move |fetch: &dyn crate::client::Fetch| client::get(fetch, &requested).ok();
    let done_origin = origin.clone();
    let started = super::run(st, work, move |st, answer, _| {
        landed(st, id, seq, now, serial, &done_origin, answer)
    });
    if !started {
        landed(st, id, seq, now, serial, &origin, None);
        return;
    }
    if with_rounds {
        read_rounds(st);
    }
}

/// Reads the rounds report while its fold is open on Work (D-1541-1): when it is opened, and
/// with each read of the page. It is read apart from the page and lands by itself, so a slow
/// report holds nothing up; a read that fails keeps the last report, as of when it was read.
pub(super) fn read_rounds(st: &mut State) {
    let now = (st.device.now)();
    let Some((id, s)) = find_with_id(st) else {
        return;
    };
    if !s.kept.rounds_wanted() {
        return;
    }
    s.rounds_seq += 1;
    let (origin, seq) = (s.origin.clone(), s.rounds_seq);
    let work =
        move |fetch: &dyn crate::client::Fetch| crate::client::rounds::get(fetch, &origin).ok();
    let started = super::run(st, work, move |st, report, _| {
        landed_rounds(st, id, seq, now, report)
    });
    if !started {
        landed_rounds(st, id, seq, now, None);
    }
}

/// "Try again" on a first read of the report that failed.
pub(super) fn retry_rounds(st: &mut State) {
    if let Some(s) = find(st) {
        s.rounds_bad = 0;
        s.rounds_failed = false;
    }
    read_rounds(st);
}

/// The rounds report asked for with its read `seq` of the screen `id` came back, or `None` when
/// it failed. A read of an earlier screen of System changes nothing: its `seq` counts from the
/// same start as this screen's.
fn landed_rounds(st: &mut State, id: u64, seq: u64, at: i64, report: Option<Rounds>) {
    let Some((now, s)) = find_with_id(st) else {
        return;
    };
    if now != id {
        return;
    }
    let mut newest = None;
    match report {
        Some(report) if seq > s.rounds_ok => {
            newest = Some(report.clone());
            s.rounds = Some(Box::new(report));
            s.rounds_at = at;
            s.rounds_ok = seq;
        }
        Some(_) => {}
        None => s.rounds_bad = s.rounds_bad.max(seq),
    }
    s.rounds_failed = s.rounds_bad > s.rounds_ok;
    let (origin, failed) = (s.origin.clone(), s.rounds_failed);
    if let Some(report) = newest {
        st.last.keep_rounds(&origin, at, report);
    }
    st.last.mark_rounds(&origin, failed);
}

/// Lands a rounds answer as if read `seq` returned it.
#[cfg(test)]
pub(super) fn land_rounds_for_test(st: &mut State, seq: u64, at: i64, report: Option<Rounds>) {
    let Some((id, _)) = find_with_id(st) else {
        return;
    };
    landed_rounds(st, id, seq, at, report);
}

/// The read on the page's schedule while System is open (console-api.md, Refresh): what Home
/// reads each time it is due. It waits while the last read has not landed. Returns whether a
/// read started.
pub(super) fn tick(st: &mut State) -> bool {
    match find(st) {
        Some(s) if !s.reading && s.retry_due.is_none() => {
            refresh(st);
            true
        }
        _ => false,
    }
}

/// Runs a System retry without changing the other pages' schedules.
pub(super) fn retry(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(s) = find(st) else { return false };
    match s.retry_due {
        Some(due) if now >= due && !s.reading => {
            read_system(st, false);
            true
        }
        Some(due) => {
            tx.wake_at(due);
            false
        }
        None => false,
    }
}

/// Read `seq` of the screen `id`, asked for at `at`, came back, or `None` for none. A successful
/// read is shared even if the page closed, unless its origin has changed or a newer read landed.
/// A read that fails after one that landed keeps what is drawn, as of when it was read, and marks
/// `yardd` not answering since the first read that failed.
fn landed(
    st: &mut State,
    id: u64,
    seq: u64,
    at: i64,
    serial: u64,
    origin: &str,
    answer: Option<client::System>,
) {
    if st.kept().as_deref() != Some(origin) {
        return;
    }
    if let Some(sys) = &answer {
        st.last.keep_system(origin, at, serial, sys);
    }
    let clock = st.clock;
    let Some((now, s)) = find_with_id(st) else {
        return;
    };
    if now != id || s.seq != seq {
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
            s.fails = 0;
            s.first_failure = None;
            s.retry_due = None;
            let origin = s.origin.clone();
            let Some((kept_at, kept)) = st.last.system(&origin) else {
                return;
            };
            let Some(s) = find(st) else { return };
            s.at = kept_at;
            s.read = Read::Ready(kept);
        }
        None => {
            // The read that was to say whether a pause or resume was taken failed: it is still
            // not known, so it keeps checking with the next read.
            s.unanswered = unanswered;
            s.fails = s.fails.saturating_add(1);
            let first = *s.first_failure.get_or_insert(at);
            if s.fails < super::home::reads::TRIES {
                s.retry_due = Some(clock + super::home::reads::backoff(s.fails));
            } else if matches!(s.read, Read::Ready(_)) {
                s.failed_at = Some(first);
            } else {
                s.read = Read::Failed;
            }
        }
    }
}

/// The head: Back, "System" and the state in one word, and the ⋯ menu that holds "Pause Yard…".
fn head(s: &System, k: &Kit, back: bool, device: &Device) -> El {
    let mut bar = super::card::bar(device).flex_wrap();
    if back {
        bar = bar.child(super::icons::back(k));
    }
    bar = bar.child(super::card::title("System", device, k));
    match &s.read {
        Read::Ready(sys) => {
            let word = system_page::word(sys, s.failed_at.is_some());
            bar = bar.child(
                text(word)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .key("system-word"),
            );
        }
        Read::Loading => bar = bar.children(super::card::waiting(false, device, k)),
        Read::Failed => bar = bar.children(super::card::waiting(true, device, k)),
    }
    bar = bar.child(rune::el().grow(1.0));
    if matches!(s.read, Read::Ready(_)) {
        bar = bar.child(super::pause::trigger(s, k));
    }
    bar
}

/// The widest the page draws, in points.
pub(super) const MOST_WIDE: f32 = 860.0;

pub(crate) fn view(s: &System, k: &Kit, back: bool, device: &Device) -> El {
    let root = col()
        .key("system")
        .w_full()
        .h_full()
        .child(head(s, k, back, device))
        .children(super::card::on(device).then(|| super::card::rule(device, k)));
    let mut body = col().w_full().max_w(MOST_WIDE).px(16.0).pb(16.0).gap(16.0);
    body = match &s.read {
        Read::Ready(sys) => return root.child(system_tabs::page(s, sys, device, k)),
        Read::Loading => body.child(text("Loading").font(k.ty.ui).color(k.c.text_muted)),
        Read::Failed => body.child(
            col()
                .gap(8.0)
                .child(
                    text("Could not read System")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("system-error"),
                )
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(refresh)
                            .build(k)
                            .key("system-try-again"),
                    ),
                ),
        ),
    };
    root.child(super::card::follow(
        col()
            .key("system-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                row()
                    .w_full()
                    .child(rune::el().grow(1.0))
                    .child(body)
                    .child(rune::el().grow(1.0)),
            ),
        device,
    ))
}

/// What the tests wait on: the System on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::System(s) if !matches!(s.read, Read::Loading))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::Fake;
    use crate::fixtures::system::SYSTEM;
    use crate::ui::system_tests::tab;
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, compare, has, home_settled, kept, runtime, texts, until,
    };
    use serde_json::{Value, json};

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
        assert!(
            !has(&rt, "system-answers") && !has(&rt, "confirm-D-131-1"),
            "System draws the answers"
        );
        assert!(!shows(&rt, "Answers recorded for you"));
    }

    /// Every frame of a host's card: its place, its element's path and what it says.
    struct Frame {
        name: String,
        path: String,
        rect: [f32; 4],
    }

    fn frames_under(all: &[rune::ElementInfo], root: &rune::ElementInfo) -> Vec<Frame> {
        let below = format!("{}/", root.path);
        all.iter()
            .filter(|e| e.path.starts_with(&below) && e.rect[2] > 0.0 && e.rect[3] > 0.0)
            // A mark's sign is an icon in its 14-point disc; the disc itself is a frame here.
            .filter(|e| e.role != "icon")
            .map(|e| Frame {
                name: e
                    .key
                    .clone()
                    .or_else(|| e.text.clone())
                    .unwrap_or_else(|| e.path.clone()),
                path: e.path.clone(),
                rect: e.rect,
            })
            .collect()
    }

    /// `a` lies within `b`, give or take half a point.
    fn within(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] >= b[0] - 0.5
            && a[1] >= b[1] - 0.5
            && a[0] + a[2] <= b[0] + b[2] + 0.5
            && a[1] + a[3] <= b[1] + b[3] + 0.5
    }

    fn apart(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] + a[2] <= b[0] + 0.5
            || b[0] + b[2] <= a[0] + 0.5
            || a[1] + a[3] <= b[1] + 0.5
            || b[1] + b[3] <= a[1] + 0.5
    }

    fn nested(a: &Frame, b: &Frame) -> bool {
        a.path.starts_with(&format!("{}/", b.path)) || b.path.starts_with(&format!("{}/", a.path))
    }

    /// Whether each dot under the element keyed `row` is filled, in the order drawn, read from the
    /// render: a filled dot's middle is not the colour of the card beside it, and a ring's is.
    fn filled(rt: &mut rune::Runtime<State>, row: &str) -> Vec<bool> {
        let all = rt.elements();
        let one = |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        let screen = one("kit-root").rect;
        let dots = frames_under(&all, one(row));
        let (w, h, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let scale = w as f32 / screen[2];
        let pixel = |x: f32, y: f32| {
            let (x, y) = ((x * scale) as u32, (y * scale) as u32);
            assert!(x < w && y < h, "a dot of {row} is off the screen");
            let at = ((y * w + x) * 4) as usize;
            [rgba[at], rgba[at + 1], rgba[at + 2]]
        };
        dots.iter()
            .filter(|f| (f.rect[2] - 8.0).abs() < 0.5 && (f.rect[3] - 8.0).abs() < 0.5)
            .map(|f| {
                let [x, y, ..] = f.rect;
                // The dots are 3 points apart, so 1.5 before one is the card.
                pixel(x + 4.0, y + 4.0) != pixel(x - 1.5, y + 4.0)
            })
            .collect()
    }

    #[test]
    fn everything_in_use_above_the_limit_is_a_filled_dot() {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        let limits = [
            // Each resource in use above its limit, on one host.
            (0, "lanes", 7, 0),
            (0, "builds", 3, 1),
            (0, "jobs", 4, 0),
            // And below it on the other, so that a ring is told from a filled dot.
            (1, "lanes", 1, 3),
            (1, "builds", 2, 3),
            (1, "jobs", 0, 2),
        ];
        for (host, what, used, limit) in limits {
            system["hosts"][host][what] = json!(limit);
            system["hosts"][host][format!("{what}_busy")] = json!(used);
        }
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        tab(&mut rt, "machines");
        rt.update(|_, tx| tx.scroll_into_view_in("system-list", "system-machines"));
        // Let what fades in finish.
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        for (host, what, used, limit) in limits {
            let row = format!("machine-{}-row-{what}", ["box", "mac"][host]);
            let mut expected = vec![true; used];
            expected.resize(used.max(limit), false);
            assert_eq!(
                filled(&mut rt, &row),
                expected,
                "{row}: {used} in use, limit {limit}"
            );
        }
    }

    #[test]
    fn a_limit_of_0_reads_off_only_with_nothing_in_use() {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        let host = &mut system["hosts"][0];
        (host["lanes"], host["lanes_busy"]) = (json!(0), json!(1));
        (host["builds"], host["builds_busy"]) = (json!(0), json!(0));
        host["waiting"]["lanes"] = json!(0);
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        rt.frame(1.0 / 60.0);
        tab(&mut rt, "machines");
        let all = rt.elements();
        let one = |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        let off = |row: &str| frames_under(&all, one(row)).iter().any(|f| f.name == "Off");
        assert!(off("machine-box-row-builds") && !off("machine-box-row-lanes"));
        let name = |key: &str| one(key).label.as_deref();
        assert_eq!(name("machine-box-lanes"), Some("1 lane in use, limit 0"));
        assert_eq!(name("machine-box-builds"), Some("0 builds in use, limit 0"));
    }

    #[test]
    fn a_draining_deploy_is_drawn() {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        // Two of a review worker's jobs beside the 4 in the hosts' job slots.
        system["draining"] = json!({"jobs": 6});
        for host in system["hosts"].as_array_mut().unwrap() {
            for limit in ["lanes", "builds", "jobs"] {
                host[limit] = json!(0);
            }
        }
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        for (size, part, name) in [
            (
                PHONE,
                "system-attention",
                "system-draining-phone-light-attention",
            ),
            (
                PHONE,
                "system-machines",
                "system-draining-phone-light-machines",
            ),
            (
                WIDE,
                "system-machines",
                "system-draining-mac-light-machines",
            ),
        ] {
            let mut rt = home(&fake, size);
            rt.update(|st, _| open(st));
            until(&mut rt, super::super::system_tests::settled);
            rt.frame(1.0 / 60.0);
            if part == "system-machines" {
                tab(&mut rt, "machines");
            }
            rt.update(move |_, tx| tx.scroll_into_view_in("system-list", part));
            rt.frame(1.0 / 60.0);
            compare(&mut rt, name);
        }
    }

    #[test]
    fn machines_with_18_lanes_and_14_waiting_overlap_no_other_frame() {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        system["hosts"][0]["lanes"] = json!(18);
        system["hosts"][0]["lanes_busy"] = json!(18);
        system["hosts"][0]["waiting"]["lanes"] = json!(14);
        // A version other than yard's, so each block draws its worker's row too.
        for host in 0..2 {
            system["hosts"][host]["worker"]["version"] = json!("0.0.9");
        }
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", system.to_string());
        // Wide, where a card holds the dots on one line, and the phone, where it must wrap them;
        // each at the default text size and at the largest, where the fixed columns are widest.
        for (size, scale) in [(WIDE, 1.0), (PHONE, 1.0), (WIDE, 3.0), (PHONE, 3.0)] {
            let at = format!("{size:?} at {scale}");
            let mut rt = home(&fake, size);
            rt.set_system_text_scale(scale);
            rt.update(|st, _| open(st));
            until(&mut rt, settled);
            rt.frame(1.0 / 60.0);
            tab(&mut rt, "machines");
            let all = rt.elements();
            let mut paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
            paths.sort();
            paths.dedup();
            assert_eq!(paths.len(), all.len(), "an element path names two elements");
            let one = |key: &str| {
                let found: Vec<_> = all
                    .iter()
                    .filter(|e| e.key.as_deref() == Some(key))
                    .collect();
                assert_eq!(found.len(), 1, "{key} at {at}");
                found[0]
            };
            let (box_, mac) = (one("machine-box"), one("machine-mac"));
            assert!(
                apart(box_.rect, mac.rect),
                "the cards overlap at {at}: {:?} {:?}",
                box_.rect,
                mac.rect
            );
            for card in [box_, mac] {
                let key = card.key.clone().unwrap();
                let inner = frames_under(&all, card);
                let mut rows = Vec::new();
                for label in ["lanes", "builds", "jobs", "disk", "memory", "worker"] {
                    let row = one(&format!("{key}-row-{label}"));
                    let own = frames_under(&all, row);
                    // The label, the value and the waiting column all draw in the row.
                    assert!(
                        own.iter().any(|f| f.name.eq_ignore_ascii_case(label)),
                        "{key} {label} label at {at}"
                    );
                    for f in &own {
                        assert!(
                            within(f.rect, row.rect),
                            "{} {:?} leaves its {key} {label} row {:?} at {at}",
                            f.name,
                            f.rect,
                            row.rect
                        );
                    }
                    // Of its own frames, those not holding one another leave each other clear.
                    for (i, a) in own.iter().enumerate() {
                        for b in own.iter().skip(i + 1).filter(|b| !nested(a, b)) {
                            assert!(
                                apart(a.rect, b.rect),
                                "{key} {label}: {} {:?} overprints {} {:?} at {at}",
                                a.name,
                                a.rect,
                                b.name,
                                b.rect
                            );
                        }
                    }
                    rows.push((label, row.rect));
                }
                // Each frame in the card is within it, and each row leaves the others clear.
                for f in &inner {
                    assert!(
                        within(f.rect, card.rect),
                        "{} {:?} leaves {key} {:?} at {at}",
                        f.name,
                        f.rect,
                        card.rect
                    );
                }
                for (i, (la, a)) in rows.iter().enumerate() {
                    for (lb, b) in rows.iter().skip(i + 1) {
                        assert!(
                            apart(*a, *b),
                            "{key}: the {la} row overprints the {lb} row at {at}"
                        );
                    }
                }
            }
            // The 14 waiting is one text, in the Lanes row of the first host, and every one of
            // its 18 dots is drawn, within that row.
            let lanes = one("machine-box-row-lanes");
            let own = frames_under(&all, lanes);
            let waiting: Vec<_> = own.iter().filter(|f| f.name == "+14 waiting").collect();
            assert_eq!(waiting.len(), 1, "the +14 waiting text at {at}");
            let dots = own
                .iter()
                .filter(|f| (f.rect[2] - 8.0).abs() < 0.5 && (f.rect[3] - 8.0).abs() < 0.5)
                .count();
            assert_eq!(dots, 18, "the lane dots at {at}");
        }
    }
}
