//! What System's page holds as console-api.md's "System" draws it: the status block and its
//! vitals, the facts line, Needs attention, Machines, Work and Fuel, and what `yardd` not
//! answering leaves of them. The tabs that hold them are in `system_tabs.rs`, the head and its
//! Pause sheet in `pause.rs`, the confirm cards in `system.rs`.

use rune::shape::Shape;
use rune::{El, FillRule, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::system::{List, System};
use super::system_tabs::Tab;
use super::{Device, State, home};
use crate::client::system::{self as client, Host, Quota};

const DAY: i64 = 86_400_000;

/// One set of status marks (console-api.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Mark {
    Bad,
    Watch,
    Good,
    Paused,
    Known,
}

impl Mark {
    fn word(self) -> &'static str {
        match self {
            Mark::Bad => "Down",
            Mark::Watch => "Watch",
            Mark::Good => "Fine",
            Mark::Paused => "Paused",
            Mark::Known => "Last known, not current",
        }
    }
}

/// The triangle of a Watch mark in a 24 by 24 box, with the "!" cut out of it: even-odd fill leaves
/// the bar and the dot as the page behind, which the warning colour stands out from.
const WATCH: &str =
    "M12 2.5 L22.5 21.5 L1.5 21.5 Z M10.5 8.5 H13.5 V14.5 H10.5 Z M10.5 16.5 H13.5 V19.5 H10.5 Z";

/// The mark: a disc holding a check or "!", a triangle holding "!", a grey disc holding two bars,
/// or a hollow ring holding a check. Its word is its accessible name.
pub(super) fn mark(m: Mark, k: &Kit) -> El {
    let (fill, sign, ink) = match m {
        Mark::Good => (Some(k.c.success.fg), "✓", k.c.bg_base),
        Mark::Watch => {
            return el().w(14.0).h(14.0).role("img").label(m.word()).shape(
                Shape::new().view_box(24.0, 24.0).fill_svg_with(
                    WATCH,
                    FillRule::EvenOdd,
                    k.c.warning.fg,
                ),
            );
        }
        Mark::Bad => (Some(k.c.danger.fg), "!", k.c.bg_base),
        Mark::Paused => (Some(k.c.text_faint), "‖", k.c.bg_base),
        Mark::Known => (None, "✓", k.c.text_faint),
    };
    let mut out = el()
        .w(14.0)
        .h(14.0)
        .radius(7.0)
        .center()
        .role("img")
        .label(m.word())
        .child(text(sign).font(k.ty.small_medium).color(ink));
    out = match fill {
        Some(c) => out.fill(c),
        None => out.border(1.0, k.c.text_faint),
    };
    out
}

/// A mark and its words, which never part at a wrap.
fn item(m: Mark, words: String, k: &Kit) -> El {
    let ink = if m == Mark::Known {
        k.c.text_faint
    } else {
        k.c.text_base
    };
    row()
        .gap(5.0)
        .center_y()
        .child(mark(m, k))
        .child(text(words).font(k.ty.small).color(ink))
}

/// `item` for a host card, whose words wrap beside their mark where the card is too narrow for
/// them on one line.
fn card_item(m: Mark, words: String, k: &Kit) -> El {
    let ink = if m == Mark::Known {
        k.c.text_faint
    } else {
        k.c.text_base
    };
    row()
        .w_full()
        .gap(5.0)
        .center_y()
        .child(mark(m, k).shrink_by(0.0))
        .child(
            text(words)
                .font(k.ty.small)
                .color(ink)
                .wrap()
                .shrink()
                .min_w(0.0),
        )
}

/// A length of time, short: "42 min", "3 h", "1 h 5 min", "4 days".
pub(super) fn span(ms: i64) -> String {
    let m = (ms.max(0) + 30_000) / 60_000;
    match m {
        0..=59 => format!("{m} min"),
        60..=2879 if m % 60 == 0 => format!("{} h", m / 60),
        60..=2879 => format!("{} h {} min", m / 60, m % 60),
        _ => format!("{} days", (m + 720) / 1440),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1e9),
        b => format!("{} MB", (b + 500_000) / 1_000_000),
    }
}

/// "Thu evening": the day and the part of it, in the device's zone.
fn day_part(at: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let t = super::local(at);
    let day = ((at + i64::from(t.offset) * 1000).div_euclid(DAY) + 4).rem_euclid(7);
    let part = match t.hour {
        0..=11 => "morning",
        12..=16 => "afternoon",
        17..=21 => "evening",
        _ => "night",
    };
    format!("{} {part}", DAYS[day as usize])
}

fn who(by: Option<&str>) -> String {
    match by {
        None | Some("owner") => "you".into(),
        Some("red-main") => "a red main branch".into(),
        Some(role) => home::name(role),
    }
}

/// The state in one word, for the head.
pub(super) fn word(sys: &client::System, down: bool) -> &'static str {
    match () {
        _ if down => "down",
        _ if paused(sys) => "paused",
        _ => "running",
    }
}

pub(super) fn paused(sys: &client::System) -> bool {
    sys.launching.as_ref().is_some_and(|l| !l.on)
}

/// One trouble or attention row: its mark, what is wrong, what is done or held up, and where it
/// opens.
struct Row {
    mark: Mark,
    says: String,
    line: String,
    opens: Opens,
}

#[derive(Clone)]
enum Opens {
    Nothing,
    /// Scrolls to one of the page's own sections, by key.
    Section(&'static str),
    Ticket(String),
    Thread(u64, String),
}

/// The trouble the read gives (console-api.md, Trouble), worst first.
fn trouble(sys: &client::System, now: i64) -> Vec<Row> {
    let mut out = Vec::new();
    let mut known = Vec::new();
    for m in sys.mains.iter().filter(|m| m.state == "red") {
        known.push((format!("main:{}", m.repo), out.len()));
        out.push(Row {
            mark: Mark::Bad,
            says: format!("main is red in {}", m.repo),
            line: "Merges there are held until it is green.".into(),
            opens: Opens::Nothing,
        });
    }
    // Each stuck job's ticket has its row and opens it; a stuck job the read names no ticket for
    // (its ticket is parked, or holds no lane) is counted in one row for the rest.
    let stuck: Vec<&client::Running> = sys.running.iter().filter(|r| r.stuck).collect();
    for r in &stuck {
        out.push(Row {
            mark: Mark::Watch,
            says: format!("{} is running longer than it should", r.ticket),
            line: "It holds its lane until it ends.".into(),
            opens: Opens::Ticket(r.ticket.clone()),
        });
    }
    match (sys.stuck as usize).saturating_sub(stuck.len()) {
        0 => {}
        n => out.push(Row {
            mark: Mark::Watch,
            says: match n {
                1 => "A job is running longer than it should".into(),
                n => format!("{n} jobs are running longer than they should"),
            },
            line: "It holds its lane until it ends.".into(),
            opens: Opens::Nothing,
        }),
    }
    for h in &sys.hosts {
        if !h.connected {
            known.push((format!("host:{}", h.name), out.len()));
            out.push(Row {
                mark: Mark::Bad,
                says: format!(
                    "{} is not connected since {}",
                    h.name,
                    h.since.map_or(String::new(), super::when)
                ),
                line: match h.lanes {
                    0 => "Nothing runs there until it is back.".into(),
                    n => format!("Its {n} lanes are idle; their tickets wait."),
                },
                opens: Opens::Section("system-machines"),
            });
        }
        if !h.past.is_empty() {
            known.push((format!("host:{}:", h.name), out.len()));
            let guards = h.past.join(" and ");
            out.push(Row {
                mark: Mark::Bad,
                says: format!(
                    "{} is past its {guards} guard{}",
                    h.name,
                    if h.past.len() > 1 { "s" } else { "" }
                ),
                line: "No new lane starts there until it is back under.".into(),
                opens: Opens::Section("system-machines"),
            });
        }
    }
    if let Some(b) = &sys.backup {
        let age = b.last_at.map(|at| now - at);
        if b.nightly_ok == Some(false) {
            out.push(Row {
                mark: Mark::Bad,
                says: "Last night's backup failed".into(),
                line: format!(
                    "The last good one to {} is {} old.",
                    b.target,
                    age.map_or("not known".into(), span)
                ),
                opens: Opens::Nothing,
            });
        } else if age.is_none_or(|a| a > 36 * 3_600_000) {
            out.push(Row {
                mark: Mark::Bad,
                says: format!(
                    "The last backup is {} old",
                    age.map_or("not known".into(), span)
                ),
                line: format!("Backups go to {}.", b.target),
                opens: Opens::Nothing,
            });
        }
    }
    // A condition the rows above already say (a red main, a host away or past a guard) joins that
    // row: its role and waiting tickets are added to the row's line and, for a row that opens
    // nothing of its own, its first ticket opens. A row about a machine opens Machines.
    for c in &sys.conditions {
        let mut line = format!("{} has it", home::name(&c.role));
        if !c.tickets.is_empty() {
            line += &format!("; {} wait on it", c.tickets.join(", "));
        }
        let opens = if c.name.starts_with("host:") {
            Opens::Section("system-machines")
        } else {
            c.tickets
                .first()
                .map_or(Opens::Nothing, |t| Opens::Ticket(t.clone()))
        };
        let said = known.iter().find(|(k, _)| {
            c.name == *k
                || c.name.starts_with(k.as_str())
                || (k.starts_with("main:")
                    && c.name.starts_with("main:")
                    && c.name.ends_with(&format!("/{}", &k[5..])))
        });
        if let Some((_, at)) = said {
            let row = &mut out[*at];
            row.line = format!("{} {line}.", row.line);
            if matches!(row.opens, Opens::Nothing) {
                row.opens = opens;
            }
            continue;
        }
        out.push(Row {
            mark: Mark::Watch,
            says: c.detail.clone().unwrap_or_else(|| c.name.clone()),
            line: format!("{line}."),
            opens,
        });
    }
    for t in &sys.trouble {
        let role = home::name(t.role.as_deref().unwrap_or_default());
        let since = super::when(t.since);
        let mut line = format!("Since {since}.");
        let says = match (t.kind.as_str(), t.count) {
            ("backup_push", n) => format!(
                "The nightly backup push has failed at {n} destination{}",
                if n == 1 { "" } else { "s" }
            ),
            ("backup_push_stale", _) => "No nightly backup push has worked".to_string(),
            // console-api.md, GET /api/system: "<Role> has no daily budget: <count> posts to it
            // since <time> started nothing." The count is posts, not tickets.
            ("unstarted", n) => {
                line = format!(
                    "{n} post{} to it since {since} started nothing.",
                    if n == 1 { "" } else { "s" }
                );
                format!("{role} has no daily budget")
            }
            ("untriaged", 1) => format!("A topic waits for {role} to triage it"),
            ("untriaged", n) => format!("{n} topics wait for {role} to triage them"),
            (kind, n) => format!("{role}: {kind} ({n})"),
        };
        out.push(Row {
            mark: Mark::Watch,
            says,
            line,
            opens: t
                .topic
                .and_then(|id| u64::try_from(id).ok())
                .map_or(Opens::Nothing, |id| Opens::Thread(id, role)),
        });
    }
    out.sort_by_key(|r| r.mark);
    out
}

/// What a subscription's fuel comes to at its reset: what is left then, or when it runs out.
#[derive(Debug, PartialEq)]
pub(super) enum Runway {
    /// Too few readings: no rate or no reset time.
    Unknown,
    Lasts {
        spare: i64,
    },
    RunsOut {
        at: i64,
        early: i64,
        share: f32,
    },
}

pub(super) fn runway(q: &Quota, now: i64) -> Runway {
    let (Some(rate), Some(reset)) = (q.rate, q.resets_at) else {
        return Runway::Unknown;
    };
    let days = (reset - now).max(0) as f64 / DAY as f64;
    let left = f64::from(q.left);
    let spare = left - rate * days;
    if spare >= 0.0 || rate <= 0.0 {
        return Runway::Lasts {
            spare: spare.round() as i64,
        };
    }
    let lasts = left / rate;
    Runway::RunsOut {
        at: now + (lasts * DAY as f64) as i64,
        early: (days - lasts).round() as i64,
        share: (lasts / days) as f32,
    }
}

/// What it will have left at reset, for ordering: least first.
fn at_reset(q: &Quota, now: i64) -> f64 {
    match (q.rate, q.resets_at) {
        (Some(rate), Some(reset)) => {
            f64::from(q.left) - rate * (reset - now).max(0) as f64 / DAY as f64
        }
        _ => f64::from(q.left),
    }
}

/// Why no new work starts, when something says so: a deploy draining, else every connected
/// machine's lane limit, or job limit, at 0.
fn stopped(sys: &client::System) -> Option<Row> {
    let (says, line) = if let Some(drain) = &sys.draining {
        // The hosts' job slots are not the count: a check holds none, and a review worker's jobs
        // are on no host here.
        let says = match drain.jobs {
            0 => "Deploying".to_owned(),
            n => format!("Deploying: waiting for {} to finish", counted(n, "job")),
        };
        (says, String::new())
    } else {
        let on: Vec<&Host> = sys.hosts.iter().filter(|h| h.connected).collect();
        let (what, busy): (_, u32) = if on.is_empty() {
            return None;
        } else if on.iter().all(|h| h.lanes == 0) {
            ("lane", on.iter().map(|h| h.lanes_busy).sum())
        } else if on.iter().all(|h| h.jobs == Some(0)) {
            ("job", on.iter().map(|h| h.jobs_busy).sum())
        } else {
            return None;
        };
        let line = match busy {
            0 => String::new(),
            n => format!("{} still finishing", counted(n, what)),
        };
        (
            format!("No new work is starting: every machine's {what} limit is 0"),
            line,
        )
    };
    Some(Row {
        mark: Mark::Watch,
        says,
        line,
        opens: Opens::Section("system-machines"),
    })
}

/// Needs attention's rows: each trouble, why no new work starts, each subscription that runs out
/// before its reset, and each host whose lanes are all taken while tickets wait.
fn attention(sys: &client::System, now: i64) -> Vec<Row> {
    let mut out = trouble(sys, now);
    out.extend(stopped(sys));
    for q in &sys.quota {
        if let Runway::RunsOut { at, early, .. } = runway(q, now) {
            out.push(Row {
                mark: Mark::Watch,
                says: format!(
                    "{} runs out {}, {early} days before it resets",
                    q.name,
                    day_part(at)
                ),
                line: "Work goes to the other subscriptions first.".into(),
                opens: Opens::Section("system-fuel"),
            });
        }
    }
    for h in &sys.hosts {
        if h.connected && h.lanes > 0 && h.lanes_busy >= h.lanes && h.waiting.lanes > 0 {
            let waits: Vec<&str> = sys
                .waiting
                .iter()
                .filter(|w| {
                    w.kind == "ready"
                        && w.why.as_ref().is_some_and(|y| {
                            y.reason == "lane_cap" && y.host.as_deref() == Some(h.name.as_str())
                        })
                })
                .map(|w| w.ticket.as_str())
                .collect();
            out.push(Row {
                mark: Mark::Watch,
                says: format!(
                    "All {} lanes on {} are taken; {} wait for one",
                    h.lanes,
                    h.name,
                    tickets(h.waiting.lanes)
                ),
                line: if waits.is_empty() {
                    "They start as lanes free.".into()
                } else {
                    format!("{} wait for a lane.", waits.join(", "))
                },
                opens: Opens::Section("system-machines"),
            });
        }
    }
    out.sort_by_key(|r| r.mark);
    out
}

fn tickets(n: u32) -> String {
    counted(n, "ticket")
}

/// "1 lane", "7 lanes".
fn counted(n: u32, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn opener(o: Opens) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| match &o {
        Opens::Nothing => {}
        Opens::Section(key) => {
            if let Some(s) = super::system::find(st) {
                s.to_section = Some(key);
            }
        }
        Opens::Ticket(id) => super::ticket::open(st, id.clone()),
        Opens::Thread(id, title) => {
            if let Some(origin) = st.kept() {
                let (id, title) = (*id, title.clone());
                super::places::route(st, id, |st| super::thread::open(st, origin, id, title));
            }
        }
    }
}

/// The status sentence led by its mark, with Resume beside it while paused.
fn status(s: &System, sys: &client::System, down: Option<i64>, now: i64, k: &Kit) -> El {
    let (m, says) = if let Some(at) = down {
        (
            Mark::Bad,
            format!(
                "yardd is not answering since {}. Nothing is running.",
                super::when(at)
            ),
        )
    } else if let Some(l) = sys.launching.as_ref().filter(|l| !l.on) {
        let why = l
            .reason
            .as_deref()
            .map_or(String::new(), |r| format!(", “{r}”"));
        (
            Mark::Paused,
            format!(
                "Yard is paused: {} paused it{why}. Nothing new starts; running jobs finish.",
                who(l.paused_by.as_deref())
            ),
        )
    } else {
        let t = trouble(sys, now);
        match t.as_slice() {
            [] => (Mark::Good, "Yard is running.".into()),
            [one] => (
                Mark::Watch,
                format!("Yard is running, with one thing to watch: {}.", one.says),
            ),
            many => (
                Mark::Watch,
                format!("Yard is running, with {} things to watch.", many.len()),
            ),
        }
    };
    let mut out = row()
        .key("system-status")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(mark(m, k))
        .child(
            text(says)
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0)
                .key("system-sentence"),
        );
    if down.is_none() && paused(sys) {
        out = out.child(
            Button::new("Resume")
                .variant(ButtonVariant::Contrast)
                .disabled(s.acting)
                .on_press(|st: &mut State| super::pause::resume(st, false))
                .build(k)
                .key("system-resume"),
        );
    }
    out
}

/// The vitals: up time, main, backup, machines, and a silent role; or, with `yardd` down, the last
/// readings with the last-known mark.
fn vitals(sys: &client::System, now: i64, down: Option<i64>, at: i64, k: &Kit) -> El {
    let known = |m: Mark| if down.is_some() { Mark::Known } else { m };
    let mut items = Vec::new();
    if down.is_some() {
        items.push(
            text(format!("Last known at {}", super::when(at)))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .key("system-last-known"),
        );
    } else if let Some(up) = sys.up_since {
        items.push(item(Mark::Good, format!("yardd up {}", span(now - up)), k));
    }
    let red: Vec<&str> = sys
        .mains
        .iter()
        .filter(|m| m.state == "red")
        .map(|m| m.repo.as_str())
        .collect();
    items.push(match red.as_slice() {
        [] => item(known(Mark::Good), "main green".into(), k),
        repos => item(
            known(Mark::Bad),
            format!("main red in {}", repos.join(", ")),
            k,
        ),
    });
    if let Some(b) = &sys.backup {
        let age = b.last_at.map_or(i64::MAX, |l| now - l);
        let m = match () {
            _ if b.nightly_ok == Some(false) || age > 36 * 3_600_000 => Mark::Bad,
            _ if age > 24 * 3_600_000 => Mark::Watch,
            _ => Mark::Good,
        };
        let words = match (down, b.last_at) {
            (_, None) => "no backup yet".into(),
            (Some(_), Some(l)) => format!("backup at {}", super::when(l)),
            (None, Some(_)) => format!("backup {} ago", span(age)),
        };
        items.push(item(known(m), words, k));
    }
    let n = sys.hosts.len();
    let on = sys.hosts.iter().filter(|h| h.connected).count();
    items.push(if on == n {
        item(known(Mark::Good), format!("{n} machines connected"), k)
    } else {
        item(
            known(Mark::Bad),
            format!("{on} of {n} machines connected"),
            k,
        )
    });
    if down.is_none()
        && let Some(s) = sys.silent.iter().min_by_key(|s| s.since)
    {
        items.push(item(
            Mark::Watch,
            format!("{} silent {}", home::name(&s.role), span(now - s.since)),
            k,
        ));
    }
    row()
        .key("system-vitals")
        .w_full()
        .flex_wrap()
        .gap(12.0)
        .children(items)
}

/// Quiet: "<version>, deployed <time>, <size>".
fn facts(sys: &client::System, k: &Kit) -> Option<El> {
    let mut parts = Vec::new();
    parts.extend(sys.version.clone());
    parts.extend(
        sys.deployed
            .as_ref()
            .map(|d| format!("deployed {}", super::when(d.at))),
    );
    parts.extend(sys.db_bytes.map(size));
    (!parts.is_empty()).then(|| {
        text(parts.join(", "))
            .font(k.ty.small)
            .color(k.c.text_faint)
            .wrap()
            .key("system-facts")
    })
}

fn attention_card(sys: &client::System, now: i64, k: &Kit) -> El {
    let rows = attention(sys, now);
    let mut card = col()
        .key("system-attention")
        .w_full()
        .gap(0.0)
        .radius(8.0)
        .border(1.0, k.c.border_muted);
    if rows.is_empty() {
        return card.padding(12.0).child(
            text("Nothing needs attention.")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    for (n, r) in rows.into_iter().enumerate() {
        card = card.child(
            row()
                .key(format!("attention-{n}"))
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(10.0)
                .role("button")
                .label(r.says.clone())
                .on_press(opener(r.opens))
                .child(mark(r.mark, k))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(r.says)
                                .font(k.ty.ui_medium)
                                .color(k.c.text_base)
                                .wrap()
                                .w_full(),
                        )
                        .children((!r.line.is_empty()).then(|| {
                            text(r.line)
                                .font(k.ty.small)
                                .color(k.c.text_muted)
                                .wrap()
                                .w_full()
                        })),
                ),
        );
    }
    card
}

/// A section: its heading and summary, "as of <time>" and dimmed while `yardd` is down.
fn section(
    key: &str,
    name: &str,
    summary: String,
    as_of: Option<i64>,
    right: Option<El>,
    body: El,
    k: &Kit,
) -> El {
    let summary = match as_of {
        Some(at) if summary.is_empty() => format!("as of {}", super::when(at)),
        Some(at) => format!("{summary}, as of {}", super::when(at)),
        None => summary,
    };
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            text(name.to_owned())
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text(summary)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .key(format!("{key}-summary"))
                .grow(1.0),
        );
    if let Some(r) = right {
        head = head.child(r);
    }
    let out = col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .child(head)
        .child(body);
    if as_of.is_some() {
        out.opacity(0.55)
    } else {
        out
    }
}

/// A filled dot for each slot in use, above the limit too, then a ring for each free one; the
/// watch colour while tickets wait. "Off" at a limit of 0 with nothing in use.
fn dots(key: String, used: u32, limit: u32, waiting: u32, what: &str, k: &Kit) -> El {
    let ink = if waiting > 0 {
        k.c.warning.fg
    } else {
        k.c.success.fg
    };
    let mut say = format!("{} in use, limit {limit}", counted(used, what));
    if waiting > 0 {
        say += &format!(", {} waiting", tickets(waiting));
    }
    // The words are the accessible name and, on hover, the tooltip.
    let mut out = row()
        .key(key)
        .gap(3.0)
        .center_y()
        .flex_wrap()
        .role("img")
        .help(say.clone())
        .label(say);
    for i in 0..used.max(limit) {
        let d = el().w(8.0).h(8.0).radius(4.0);
        out = out.child(if i < used {
            d.fill(ink)
        } else {
            d.border(1.0, k.c.text_faint)
        });
    }
    if used == 0 && limit == 0 {
        out = out.child(text("Off").font(k.ty.small).color(k.c.text_faint));
    }
    out
}

/// A row's waiting column: "+<n> waiting", or empty at the same width while nothing waits, so
/// its coming and going moves nothing.
fn waits(waiting: u32, k: &Kit) -> El {
    let cell = el().w(k.text_size(WAIT_W)).shrink_by(0.0);
    if waiting == 0 {
        return cell;
    }
    cell.child(
        text(format!("+{waiting} waiting"))
            .font(k.ty.small)
            .color(k.c.warning.fg),
    )
}

/// Disk and Memory: a mark and "<n> GB free", or "not known".
fn gauge(h: &Host, disk: bool, k: &Kit) -> El {
    match reading(h, disk) {
        Some((m, words)) => card_item(m, words, k),
        None => text("not known").font(k.ty.small).color(k.c.text_faint),
    }
}

/// Disk or Memory's mark and "<n> GB free", bad past the host's floor and watch within twice
/// it; none when not known.
fn reading(h: &Host, disk: bool) -> Option<(Mark, String)> {
    let g = h.gauges.as_ref()?;
    let (free_gb, floor) = if disk {
        let d = g.disks.iter().find(|d| d.lanes).or(g.disks.first())?;
        (d.free_gb as f64, d.min_free_gb as f64)
    } else {
        let m = g.memory.as_ref()?;
        let pct = g.min_avail_mem_pct.unwrap_or(10.0);
        (
            m.avail_mb as f64 / 1024.0,
            m.total_mb as f64 / 1024.0 * pct / 100.0,
        )
    };
    let past = h
        .past
        .iter()
        .any(|p| p == if disk { "disk" } else { "memory" });
    let m = match () {
        _ if past || free_gb < floor => Mark::Bad,
        _ if free_gb < 2.0 * floor => Mark::Watch,
        _ => Mark::Good,
    };
    Some((m, format!("{} GB free", free_gb.round() as i64)))
}

fn worker(h: &Host, k: &Kit) -> El {
    let mut out = col().gap(2.0);
    out = out.child(match version(h) {
        Some(v) => text(v).font(k.ty.small).color(k.c.text_muted).wrap(),
        None => text("not known").font(k.ty.small).color(k.c.text_faint),
    });
    if let Some((m, words)) = token(h) {
        out = out.child(card_item(m, words, k));
    }
    out
}

/// The worker's version and threads, when known.
fn version(h: &Host) -> Option<String> {
    let w = h.worker.as_ref()?;
    Some(match w.threads {
        Some(n) => format!("{}, {n} threads", w.version),
        None => w.version.clone(),
    })
}

/// The worker token's mark and words, when there is one to say.
fn token(h: &Host) -> Option<(Mark, String)> {
    let t = h.worker_token.as_ref()?;
    Some(match t.state.as_str() {
        "expired" => (Mark::Bad, "token expired".to_owned()),
        "expires_soon" => (
            Mark::Watch,
            format!("token expires in {} days", t.days.unwrap_or(0)),
        ),
        "not_issued" => (Mark::Watch, "no token issued".to_owned()),
        other => (Mark::Watch, format!("token {other}")),
    })
}

/// The page's width from which Fuel's rows keep to one line.
pub(super) const FUEL_ONE_LINE: f32 = 758.0;
/// A host card's least width; Machines draws as many columns of cards as fit at it.
const CARD_MIN: f32 = 300.0;
/// The gap between host cards.
const CARD_GAP: f32 = 12.0;
/// A card's label column, at the default text size.
const LABEL_W: f32 = 64.0;
/// A card's waiting column, at the default text size.
const WAIT_W: f32 = 80.0;
/// The least a row's value may have beside its label and waiting column, before the label takes
/// a line above them.
const VALUE_MIN: f32 = 64.0;

/// Machines' cards across `width`: how many fit at `CARD_MIN` or more, and each one's width.
pub(super) fn cards(width: f32) -> (usize, f32) {
    let n = (((width + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor() as usize).max(1);
    let w = ((width - CARD_GAP * (n - 1) as f32) / n as f32).floor();
    (n, w)
}

/// The page's own width, in points: the main column's, at most `view`'s 860 wide, less its
/// 16-point padding on each side. Beside the left column (from `WIDE`) the main column is what
/// the window leaves of it.
pub(super) fn content(pane: f32) -> f32 {
    let main = if pane >= super::WIDE {
        pane - super::split::LEFT
    } else {
        pane
    };
    main.min(super::system::MOST_WIDE) - 32.0
}

/// Machines: a grid of host cards, as many columns as fit at `CARD_MIN` or more each. A card is
/// the host's name, then a row per column: the label in a fixed-width column, the value wrapping
/// to its right, and the waiting column at the row's right.
fn machines(sys: &client::System, width: f32, down: Option<i64>, at: i64, k: &Kit) -> El {
    let (_, card_w) = cards(width);
    let mut grid = row().w_full().flex_wrap().gap(CARD_GAP);
    for h in &sys.hosts {
        let key = format!("machine-{}", h.name);
        let name = text(h.name.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base);
        let card = col()
            .key(key.clone())
            .w(card_w)
            .padding(12.0)
            .gap(6.0)
            .radius(8.0)
            .border(1.0, k.c.border_muted);
        if !h.connected {
            let since = h
                .since
                .map_or(String::new(), |t| format!(" since {}", super::when(t)));
            grid = grid.child(
                card.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .flex_wrap()
                        .child(mark(Mark::Bad, k))
                        .child(name)
                        .child(
                            text(format!("not connected{since}"))
                                .font(k.ty.small)
                                .color(k.c.danger.fg)
                                .wrap(),
                        ),
                ),
            );
            continue;
        }
        let rows = [
            (
                "Lanes",
                dots(
                    format!("{key}-lanes"),
                    h.lanes_busy,
                    h.lanes,
                    h.waiting.lanes,
                    "lane",
                    k,
                ),
                h.waiting.lanes,
            ),
            (
                "Builds",
                dots(
                    format!("{key}-builds"),
                    h.builds_busy,
                    h.builds,
                    h.waiting.builds,
                    "build",
                    k,
                ),
                h.waiting.builds,
            ),
            (
                "Jobs",
                match h.jobs {
                    Some(cap) => dots(
                        format!("{key}-jobs"),
                        h.jobs_busy,
                        cap,
                        h.waiting.jobs,
                        "job slot",
                        k,
                    ),
                    None => text(format!("{} running, no cap", h.jobs_busy))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                },
                h.waiting.jobs,
            ),
            ("Disk", gauge(h, true, k), 0),
            ("Memory", gauge(h, false, k), 0),
            ("Worker", worker(h, k), 0),
        ];
        let mut card = card.child(name.wrap().w_full());
        // Where the label, the waiting column and a least value do not fit side by side, the label
        // takes a line above the value and the waiting column: decided by the widths alone, so
        // the waits coming and going change no row.
        let stacked = k.text_size(LABEL_W) + k.text_size(WAIT_W) + 16.0 + VALUE_MIN > card_w - 26.0;
        for (i, (words, value, waiting)) in rows.into_iter().enumerate() {
            let label = text(words)
                .font(k.ty.small)
                .color(k.c.text_faint)
                .w(k.text_size(LABEL_W))
                .shrink_by(0.0);
            let value = col().grow(1.0).min_w(0.0).child(value.w_full());
            let key = format!("{key}-row-{}", words.to_lowercase());
            let line = if stacked {
                let mut line = col().key(key).w_full().gap(2.0).child(label).child(value);
                // Lanes, Builds and Jobs keep a line for the wait, empty while nothing waits.
                if i < 3 {
                    line = line.child(
                        text(if waiting > 0 {
                            format!("+{waiting} waiting")
                        } else {
                            "\u{a0}".to_owned()
                        })
                        .font(k.ty.small)
                        .color(k.c.warning.fg),
                    );
                }
                line
            } else {
                row()
                    .key(key)
                    .w_full()
                    .gap(8.0)
                    .child(label)
                    .child(value)
                    .child(waits(waiting, k))
            };
            card = card.child(line);
        }
        grid = grid.child(card);
    }
    let mut body = col().w_full().child(grid);
    if sys.hosts.is_empty() {
        body = body.child(
            text("No machines.")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let n = sys.hosts.len();
    let on = sys.hosts.iter().filter(|h| h.connected).count();
    let summary = if on == n {
        format!("{on} connected")
    } else {
        format!("{on} of {n} connected")
    };
    section(
        "system-machines",
        "Machines",
        summary,
        down.map(|_| at),
        None,
        body,
        k,
    )
}

fn parked(sys: &client::System) -> Vec<&client::Waiting> {
    let mut out: Vec<_> = sys
        .waiting
        .iter()
        .filter(|w| w.kind == "owner" || w.kind == "role")
        .collect();
    out.sort_by_key(|w| std::cmp::Reverse(w.since.unwrap_or(0)));
    out
}

fn ready(sys: &client::System) -> Vec<&client::Waiting> {
    sys.waiting.iter().filter(|w| w.kind == "ready").collect()
}

/// A work row: the ticket, its title and what is known of it. Under 900 points the cause, taker
/// and age take a line of their own under the title, wrapping there, so the title keeps the width
/// that is left of the ticket's number (console-api.md, the phone's reflow).
fn work_row(
    key: String,
    ticket: &str,
    title: &str,
    rest: Vec<String>,
    narrow: bool,
    k: &Kit,
) -> El {
    let id = ticket.to_owned();
    let number = k.text_size(44.0);
    let mut head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            text(ticket.to_owned())
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .w(number),
        )
        .child(
            text(title.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
    let parts = rest
        .into_iter()
        .map(|part| text(part).font(k.ty.small).color(k.c.text_muted).wrap());
    let outer = col()
        .key(key)
        .w_full()
        .py(4.0)
        .role("button")
        .label(format!("{ticket} {title}"))
        .on_press(opener(Opens::Ticket(id)));
    if narrow {
        let mut line = row()
            .w_full()
            .min_w(0.0)
            .pl(number + 10.0)
            .gap(10.0)
            .flex_wrap();
        for part in parts {
            line = line.child(part);
        }
        outer.gap(2.0).child(head).child(line)
    } else {
        for part in parts {
            head = head.child(part);
        }
        outer.child(head)
    }
}

/// The tickets Work lists, over its three lists.
pub(super) fn work_count(sys: &client::System) -> usize {
    sys.running.len() + parked(sys).len() + ready(sys).len()
}

/// Work: the three counts and a switch between the lists, Running first.
fn work(
    s: &System,
    sys: &client::System,
    now: i64,
    down: Option<i64>,
    at: i64,
    narrow: bool,
    k: &Kit,
) -> El {
    let parked = parked(sys);
    let ready = ready(sys);
    let counts = [
        (List::Running, "Running", sys.running.len()),
        (List::Parked, "Parked", parked.len()),
        (List::Waiting, "Waiting", ready.len()),
    ];
    // Where the heading's line leaves the three buttons no room, they wrap onto a line of their
    // own and onto more, none hidden.
    let mut switch = row()
        .key("work-switch")
        .flex_wrap()
        .shrink()
        .min_w(0.0)
        .gap(2.0);
    for (list, name, n) in counts {
        switch = switch.child(
            Button::new(format!("{name} {n}"))
                .variant(if s.list == list {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |st: &mut State| {
                    if let Some(s) = super::system::find(st) {
                        s.list = list;
                    }
                })
                .build(k)
                .key(format!("work-{}", name.to_lowercase())),
        );
    }
    let mut body = col().w_full().gap(2.0);
    let empty = |words: &str| {
        text(words.to_owned())
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap()
    };
    match s.list {
        List::Running => {
            for r in &sys.running {
                let mut rest = vec![r.step.clone()];
                rest.extend(r.host.clone());
                rest.extend(r.since.map(|t| span(now - t)));
                body = body.child(work_row(
                    format!("running-{}", r.ticket),
                    &r.ticket,
                    &r.title,
                    rest,
                    narrow,
                    k,
                ));
            }
            if sys.running.is_empty() {
                body = body.child(empty("Nothing is running."));
            }
        }
        List::Parked => {
            for w in &parked {
                let mut rest = Vec::new();
                rest.extend(w.park.as_ref().map(|p| p.cause.clone()));
                rest.extend(w.on.as_deref().map(home::name));
                rest.extend(w.since.map(|t| span(now - t)));
                body = body.child(work_row(
                    format!("parked-{}", w.ticket),
                    &w.ticket,
                    &w.title,
                    rest,
                    narrow,
                    k,
                ));
            }
            if parked.is_empty() {
                body = body.child(empty("Nothing is parked."));
            }
        }
        List::Waiting => {
            for w in &ready {
                let why = w.why.as_ref().map_or("Not looked at yet".into(), |y| {
                    y.detail
                        .clone()
                        .unwrap_or_else(|| y.reason.replace('_', " "))
                });
                body = body.child(work_row(
                    format!("waiting-{}", w.ticket),
                    &w.ticket,
                    &w.title,
                    vec![why],
                    narrow,
                    k,
                ));
            }
            if ready.is_empty() {
                body = body.child(empty("Nothing waits for a lane."));
            }
        }
    }
    let summary = format!(
        "{} running, {} parked, {} waiting",
        sys.running.len(),
        parked.len(),
        ready.len()
    );
    section(
        "system-work",
        "Work",
        summary,
        down.map(|_| at),
        Some(switch),
        body,
        k,
    )
}

/// The runway: a bar from now to the reset, good to the end where it lasts; where it runs out,
/// the watch colour to that moment, hatched to the end, the watch mark at the break.
fn bar(r: &Runway, first: bool, k: &Kit) -> El {
    const W: f32 = 160.0;
    let mut track = row().w(W).h(8.0).radius(4.0).fill(k.c.bg_deep);
    match r {
        Runway::Lasts { .. } => {
            track = track.child(el().w(W).h(8.0).radius(4.0).fill(k.c.success.fg))
        }
        Runway::RunsOut { share, .. } => {
            let filled = (W * share.clamp(0.0, 1.0)).round();
            let mut hatch = row().w(W - filled).h(8.0).gap(3.0);
            for _ in 0..((W - filled) / 5.0) as usize {
                hatch = hatch.child(el().w(2.0).h(8.0).fill(k.c.warning.fg.alpha(0.45)));
            }
            track = track
                .child(el().w(filled).h(8.0).radius(4.0).fill(k.c.warning.fg))
                .child(hatch);
        }
        Runway::Unknown => {}
    }
    let mut out = col().gap(2.0).child(track);
    if let Runway::RunsOut { share, .. } = r {
        out = out.child(
            row()
                .w(W)
                .child(el().w((W * share.clamp(0.0, 1.0) - 7.0).max(0.0)))
                .child(mark(Mark::Watch, k)),
        );
    }
    if first {
        out = out.child(
            row()
                .w(W)
                .child(text("now").font(k.ty.small).color(k.c.text_faint).grow(1.0))
                .child(text("reset").font(k.ty.small).color(k.c.text_faint)),
        );
    }
    out
}

/// Fuel: one row per subscription, least left at reset first.
fn fuel(sys: &client::System, now: i64, wide: bool, down: Option<i64>, at: i64, k: &Kit) -> El {
    let mut quota: Vec<&Quota> = sys.quota.iter().collect();
    quota.sort_by(|a, b| at_reset(a, now).total_cmp(&at_reset(b, now)));
    let short = quota
        .iter()
        .filter(|q| matches!(runway(q, now), Runway::RunsOut { .. }))
        .count();
    let mut body = col().w_full().gap(8.0);
    if quota.is_empty() {
        body = body.child(text("Not known").font(k.ty.ui).color(k.c.text_muted).wrap());
    }
    let mut first = true;
    for q in quota {
        let r = runway(q, now);
        let mut cells = vec![
            text(q.name.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .w(k.text_size(90.0)),
            text(format!("{}% left", q.left))
                .font(k.ty.small)
                .color(if matches!(r, Runway::RunsOut { .. }) {
                    k.c.warning.fg
                } else {
                    k.c.text_base
                })
                .w(k.text_size(64.0)),
        ];
        if r != Runway::Unknown {
            cells.push(bar(&r, first, k).key(format!("fuel-{}-runway", q.name)));
            first = false;
        }
        match r {
            Runway::Lasts { spare } => cells.push(
                text(format!("lasts, {spare}% to spare"))
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            ),
            Runway::RunsOut { at, early, .. } => cells.push(item(
                Mark::Watch,
                format!("runs out {}, {early} days early", day_part(at)),
                k,
            )),
            Runway::Unknown => {}
        }
        cells.push(text(q.reset.clone()).font(k.ty.small).color(k.c.text_muted));
        let burn = q
            .rate
            .map(|r| format!("{r:.1}% a day over the last 24 hours"));
        let rate = burn.as_ref().map_or(String::new(), |b| format!(", {b}"));
        let mut line = row()
            .key(format!("fuel-{}", q.name))
            .w_full()
            .gap(10.0)
            .center_y()
            .label(format!("{}, {}% left{rate}", q.name, q.left))
            .children(cells);
        // Hover shows the burn rate, as the accessible name says it.
        if let Some(burn) = burn {
            line = line.help(burn);
        }
        if !wide {
            line = line.flex_wrap();
        }
        body = body.child(line);
    }
    let summary = format!("{short} of {} run out before their reset", sys.quota.len());
    section(
        "system-fuel",
        "Fuel",
        summary,
        down.map(|_| at),
        None,
        body,
        k,
    )
}

/// The page's `yardd` not answering time, the time of the read drawn, and the time its ages and
/// runways run to: while `yardd` does not answer they do not run on.
fn times(s: &System, device: &Device) -> (Option<i64>, i64, i64) {
    let (down, at) = (s.failed_at, s.at);
    (down, at, if down.is_some() { at } else { (device.now)() })
}

/// The status block above the tabs: the status sentence with Resume, the vitals under it, and
/// while `yardd` does not answer how to start it.
pub(super) fn block(
    s: &System,
    sys: &client::System,
    origin: &str,
    device: &Device,
    k: &Kit,
) -> El {
    let (down, at, now) = times(s, device);
    let mut out = vec![status(s, sys, down, now, k)];
    if let Some(note) = &s.note {
        out.push(
            text(note.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .key("system-note"),
        );
    }
    out.push(vitals(sys, now, down, at, k));
    if down.is_some() {
        let host = origin
            .split("://")
            .nth(1)
            .unwrap_or(origin)
            .split(['/', ':'])
            .next()
            .unwrap_or_default();
        let with = sys
            .start_command
            .as_ref()
            .map_or(String::new(), |c| format!(" with `{c}`"));
        // Jobs, not tickets: `running[]` is a row per ticket with a job or a held lane, so the
        // count is the job slots in use. None in use, and there is nothing to pick up.
        let n: u32 = sys.hosts.iter().map(|h| h.jobs_busy).sum();
        let picks = match n {
            0 => String::new(),
            1 => " The 1 running job picks up where it left off.".into(),
            n => format!(" The {n} running jobs pick up where they left off."),
        };
        out.push(
            text(format!("Start it on {host}{with}.{picks}"))
                .font(k.ty.small)
                .color(k.c.text_base)
                .wrap()
                .w_full()
                .key("system-start"),
        );
    }
    col().w_full().gap(8.0).children(out)
}

/// What the open tab holds, from the read the page last drew.
pub(super) fn body(
    tab: Tab,
    s: &System,
    sys: &client::System,
    device: &Device,
    k: &Kit,
) -> Vec<El> {
    let (down, at, now) = times(s, device);
    let width = content(device.pane[0]);
    match tab {
        Tab::Overview => {
            let mut out = Vec::new();
            if down.is_none() {
                out.push(attention_card(sys, now, k));
            }
            match facts(sys, k) {
                Some(facts) => out.push(section(
                    "system-version",
                    "Version",
                    String::new(),
                    down.map(|_| at),
                    None,
                    facts,
                    k,
                )),
                // With no Needs attention while `yardd` does not answer, the tab still says
                // something.
                None if out.is_empty() => out.push(
                    text("Version not known")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap(),
                ),
                None => {}
            }
            out
        }
        Tab::Work => {
            let narrow = device.pane[0] < super::WIDE;
            vec![
                work(s, sys, now, down, at, narrow, k),
                super::rounds::fold(s, device, k),
            ]
        }
        Tab::Machines => vec![machines(sys, width, down, at, k)],
        Tab::Fuel => {
            let wide = width >= FUEL_ONE_LINE && k.text_scale() <= 1.0;
            vec![fuel(sys, now, wide, down, at, k)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::system::{QUOTA, SYSTEM, TROUBLE};

    const NOW: i64 = 1_796_212_800_000;

    fn read(json: &str) -> client::System {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn spans_read_short() {
        assert_eq!(span(42 * 60_000), "42 min");
        assert_eq!(span(3 * 3_600_000), "3 h");
        assert_eq!(span(65 * 60_000), "1 h 5 min");
        assert_eq!(span(4 * DAY), "4 days");
        assert_eq!(size(412_000_000), "412 MB");
    }

    #[test]
    fn a_runway_lasts_or_runs_out_early_and_with_too_few_readings_is_not_drawn() {
        let mut q = read(QUOTA).quota.remove(1);
        q.rate = None;
        q.resets_at = None;
        assert_eq!(runway(&q, NOW), Runway::Unknown);
        q.rate = Some(4.0);
        q.resets_at = Some(NOW + 2 * DAY);
        assert_eq!(runway(&q, NOW), Runway::Lasts { spare: 4 });
        q.rate = Some(12.0);
        let Runway::RunsOut { at, early, .. } = runway(&q, NOW) else {
            panic!()
        };
        assert_eq!((at, early), (NOW + DAY, 1));
        q.resets_at = Some(NOW + 5 * DAY);
        assert!(matches!(runway(&q, NOW), Runway::RunsOut { early: 4, .. }));
    }

    #[test]
    fn an_unstarted_role_says_it_has_no_daily_budget_and_counts_posts() {
        let mut sys = read(SYSTEM);
        let rows = trouble(&sys, NOW);
        let row = rows
            .iter()
            .find(|r| r.says == "Design has no daily budget")
            .expect("the role with no daily budget is named");
        assert!(
            row.line.starts_with("3 posts to it since ") && row.line.ends_with(" started nothing."),
            "{}",
            row.line
        );
        assert!(!rows.iter().any(|r| r.says.contains("ticket")));
        let at = sys.trouble.iter().position(|t| t.kind == "unstarted");
        sys.trouble[at.unwrap()].count = 1;
        let rows = trouble(&sys, NOW);
        let one = rows.iter().find(|r| r.says == "Design has no daily budget");
        assert!(one.unwrap().line.starts_with("1 post to it since "));
    }

    #[test]
    fn a_backup_push_trouble_with_no_role_is_read_and_said() {
        let mut v: serde_json::Value = serde_json::from_str(SYSTEM).unwrap();
        v["trouble"] = serde_json::json!([
            {"kind": "backup_push", "role": null, "count": 2, "since": 1796205000000i64, "topic": null},
            {"kind": "backup_push_stale", "role": null, "count": 1, "since": 1796200000000i64, "topic": null},
        ]);
        let sys: client::System = serde_json::from_value(v).unwrap();
        let says: Vec<String> = trouble(&sys, NOW).into_iter().map(|r| r.says).collect();
        assert!(says.contains(&"The nightly backup push has failed at 2 destinations".to_owned()));
        assert!(says.contains(&"No nightly backup push has worked".to_owned()));
        assert!(
            crate::ui::home::status(&sys)
                .starts_with("The nightly backup push has failed at 2 destinations since")
        );
    }

    #[test]
    fn trouble_is_said_once_and_worst_first() {
        let sys = read(TROUBLE);
        let says: Vec<String> = trouble(&sys, NOW).into_iter().map(|r| r.says).collect();
        assert_eq!(says[0], "main is red in yard");
        assert!(
            says.iter()
                .any(|s| s.starts_with("mac is not connected since"))
        );
        assert!(says.contains(&"box is past its disk and memory guards".to_owned()));
        assert!(says.contains(&"Last night's backup failed".to_owned()));
        assert!(
            !says
                .iter()
                .any(|s| s.starts_with("host:") || s.starts_with("Failed: test")),
            "{says:?}"
        );
        assert!(read(SYSTEM).hosts.iter().all(|h| h.connected));
    }

    /// The rows that say why no new work starts, as what is wrong and the line under it, over
    /// SYSTEM with `edit` applied.
    fn why_stopped(edit: impl FnOnce(&mut client::System)) -> Vec<(String, String)> {
        let mut sys = read(SYSTEM);
        edit(&mut sys);
        attention(&sys, NOW)
            .into_iter()
            .filter(|r| r.says.starts_with("No new work") || r.says.starts_with("Deploying"))
            .map(|r| (r.says, r.line))
            .collect()
    }

    /// Every host at a lane limit of 0, with `busy` lanes still in use on each.
    fn no_lanes(sys: &mut client::System, busy: u32) {
        for host in &mut sys.hosts {
            (host.lanes, host.lanes_busy) = (0, busy);
        }
    }

    fn row(says: &str, line: &str) -> Vec<(String, String)> {
        vec![(says.to_owned(), line.to_owned())]
    }

    const NO_LANES: &str = "No new work is starting: every machine's lane limit is 0";
    const NO_JOBS: &str = "No new work is starting: every machine's job limit is 0";

    #[test]
    fn one_machine_at_a_limit_of_0_among_others_stops_nothing() {
        assert_eq!(why_stopped(|_| ()), []);
        assert_eq!(why_stopped(|sys| sys.hosts[0].lanes = 0), []);
        assert_eq!(why_stopped(|sys| sys.hosts[0].jobs = Some(0)), []);
        // A machine with no job cap takes any number.
        let uncapped = |sys: &mut client::System| {
            sys.hosts[0].jobs = Some(0);
            sys.hosts[1].jobs = None;
        };
        assert_eq!(why_stopped(uncapped), []);
    }

    #[test]
    fn every_connected_machine_at_0_is_one_row_that_counts_what_is_still_finishing() {
        assert_eq!(
            why_stopped(|sys| no_lanes(sys, 0)),
            row(NO_LANES, ""),
            "none in use"
        );
        assert_eq!(
            why_stopped(|sys| no_lanes(sys, 4)),
            row(NO_LANES, "8 lanes still finishing")
        );
        // A machine that is not connected takes no work, so neither its limit nor its use counts.
        let one_gone = |sys: &mut client::System| {
            no_lanes(sys, 1);
            sys.hosts[1].lanes = 2;
            sys.hosts[1].connected = false;
        };
        assert_eq!(
            why_stopped(one_gone),
            row(NO_LANES, "1 lane still finishing")
        );
        let none_connected = |sys: &mut client::System| {
            no_lanes(sys, 0);
            sys.hosts.iter_mut().for_each(|h| h.connected = false);
        };
        assert_eq!(why_stopped(none_connected), []);
        let jobs = |sys: &mut client::System| {
            sys.hosts.iter_mut().for_each(|h| h.jobs = Some(0));
        };
        assert_eq!(why_stopped(jobs), row(NO_JOBS, "4 jobs still finishing"));
        let both = |sys: &mut client::System| {
            jobs(sys);
            no_lanes(sys, 0);
        };
        assert_eq!(why_stopped(both), row(NO_LANES, ""), "the lanes are named");
    }

    #[test]
    fn a_draining_deploy_counts_the_jobs_it_waits_for_in_place_of_the_limits() {
        // The hosts' own job slots, 4 of them busy, say nothing of the count.
        let draining = |jobs: u32| {
            why_stopped(move |sys| {
                sys.draining = Some(client::Draining { jobs });
                no_lanes(sys, 2);
            })
        };
        assert_eq!(
            draining(3),
            row("Deploying: waiting for 3 jobs to finish", "")
        );
        assert_eq!(
            draining(1),
            row("Deploying: waiting for 1 job to finish", "")
        );
        assert_eq!(draining(0), row("Deploying", ""));
        // The row shows whatever the limits are.
        assert_eq!(
            why_stopped(|sys| sys.draining = Some(client::Draining { jobs: 6 })),
            row("Deploying: waiting for 6 jobs to finish", "")
        );
    }
}
