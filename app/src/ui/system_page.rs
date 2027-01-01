//! What System's page holds as console-api.md's "System" draws it: the status block and its
//! vitals, the facts line, Needs attention (its rows are the System panel's too), what each tab holds, the status marks and section
//! heading they share, and what `yardd` not answering leaves of them. Machines and its check times
//! are in `system_machines.rs`, Work in `system_work.rs`, Fuel in `system_fuel.rs`, Overview's
//! At a glance in `system_glance.rs`, the tabs in `system_tabs.rs`, the head and its Pause sheet in `pause.rs`, the confirm cards in `system.rs`.

use rune::shape::Shape;
use rune::{El, FillRule, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::system::System;
use super::system_fuel::fuel;
use super::system_glance::at_a_glance;
use super::system_machines::machines;
use super::system_tabs::Tab;
use super::system_work::{phases, work};
use super::{Device, State, home};
use crate::client::system::{self as client, Host};

pub(super) const DAY: i64 = 86_400_000;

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
        Mark::Good => (Some(k.c.success.fg), &super::icons::CHECK, k.c.bg_base),
        Mark::Watch => {
            return el().w(14.0).h(14.0).role("img").label(m.word()).shape(
                Shape::new().view_box(24.0, 24.0).fill_svg_with(
                    WATCH,
                    FillRule::EvenOdd,
                    k.c.warning.fg,
                ),
            );
        }
        Mark::Bad => (Some(k.c.danger.fg), &super::icons::BANG, k.c.bg_base),
        Mark::Paused => (Some(k.c.text_faint), &super::icons::PAUSE, k.c.bg_base),
        Mark::Known => (None, &super::icons::CHECK, k.c.text_faint),
    };
    let mut out = el()
        .w(14.0)
        .h(14.0)
        .radius(7.0)
        .center()
        .role("img")
        .label(m.word())
        .child(super::icons::mark(sign, k.ty.small_medium.size, ink));
    out = match fill {
        Some(c) => out.fill(c),
        None => out.border(1.0, k.c.text_faint),
    };
    out
}

/// A mark and its words, which never part at a wrap.
pub(super) fn item(m: Mark, words: String, k: &Kit) -> El {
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

/// `item` for a machine block, whose words wrap beside their mark where the card is too narrow for
/// them on one line.
pub(super) fn card_item(m: Mark, words: String, k: &Kit) -> El {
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
pub(super) fn day_part(at: i64) -> String {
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
        _ if sys.stalled.is_some() => "stalled",
        _ => "running",
    }
}

pub(super) fn paused(sys: &client::System) -> bool {
    sys.launching.as_ref().is_some_and(|l| !l.on)
}

/// One trouble or attention row: its mark, what is wrong, what is done or held up, and where it
/// opens.
pub(super) struct Row {
    pub(super) mark: Mark,
    pub(super) says: String,
    pub(super) line: String,
    pub(super) opens: Opens,
}

#[derive(Clone)]
pub(super) enum Opens {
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
        if !h.connected && !h.asleep() && !h.waking() {
            known.push((format!("host:{}", h.name), out.len()));
            out.push(Row {
                mark: Mark::Bad,
                says: format!(
                    "{} is not connected since {}",
                    h.shown(),
                    h.since.map_or(String::new(), super::when)
                ),
                line: match h.lanes {
                    0 => "Nothing runs there until it is back.".into(),
                    n => format!("Its {n} lanes are idle; their tickets wait."),
                },
                opens: Opens::Section("system-machines"),
            });
        }
        if !h.past.is_empty() && !h.asleep() {
            known.push((format!("host:{}:", h.name), out.len()));
            let guards = h.past.join(" and ");
            out.push(Row {
                mark: Mark::Bad,
                says: format!(
                    "{} is past its {guards} guard{}",
                    h.shown(),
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
        if let Some(host) = c
            .name
            .strip_prefix("host:")
            .and_then(|s| s.split(':').next())
            && sys.hosts.iter().any(|h| h.name == host && h.asleep())
        {
            continue;
        }
        let eligible = if let Some(repo) = c.name.strip_prefix("main:") {
            !repo.is_empty()
        } else if let Some(host) = c.name.strip_prefix("host:") {
            match host.split_once(':') {
                None => !host.is_empty(),
                Some((name, suffix)) => !name.is_empty() && matches!(suffix, "disk" | "memory"),
            }
        } else {
            false
        };
        if !eligible {
            continue;
        }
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
        let on: Vec<&Host> = sys
            .hosts
            .iter()
            .filter(|h| h.connected && !h.asleep())
            .collect();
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
pub(super) fn attention(sys: &client::System, now: i64) -> Vec<Row> {
    let mut out = trouble(sys, now);
    out.extend(stopped(sys));
    out.sort_by_key(|r| r.mark);
    out
}

pub(super) fn tickets(n: u32) -> String {
    counted(n, "ticket")
}

/// "1 lane", "7 lanes".
pub(super) fn counted(n: u32, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

pub(super) fn opener(o: Opens) -> impl Fn(&mut State) + 'static {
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
    } else if let Some(stall) = &sys.stalled {
        let at = super::when(stall.since);
        let says = match &stall.step {
            None => {
                format!("Yard has stopped starting work. Its last check for work finished {at}.")
            }
            Some(step) => format!(
                "Yard's last full check for work finished {at}. The one running now is at: {step}."
            ),
        };
        (Mark::Bad, says)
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
    let n = sys.hosts.iter().filter(|h| !h.asleep()).count();
    let on = sys
        .hosts
        .iter()
        .filter(|h| h.connected && !h.asleep())
        .count();
    let machine = if n == 1 { "machine" } else { "machines" };
    let missing = sys
        .hosts
        .iter()
        .any(|h| !h.connected && !h.asleep() && !h.waking());
    items.push(if on == n {
        item(known(Mark::Good), format!("{n} {machine} connected"), k)
    } else {
        item(
            known(if missing { Mark::Bad } else { Mark::Good }),
            format!("{on} of {n} {machine} connected"),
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
        let (says, opens) = (r.says.clone(), r.opens.clone());
        card = card.child(
            attention_row(r, k)
                .key(format!("attention-{n}"))
                .role("button")
                .label(says)
                .on_press(opener(opens)),
        );
    }
    card
}

/// One Needs attention row as the page and the System panel (`system_panel.rs`) draw it. Each
/// adds its own key and press.
pub(super) fn attention_row(r: Row, k: &Kit) -> El {
    row()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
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
        )
}

/// A section: its heading and summary, "as of <time>" and dimmed while `yardd` is down.
pub(super) fn section(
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
            out.push(at_a_glance(sys, now, down.map(|_| at), k));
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
                None if down.is_some() => out.push(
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
            let mut out = vec![work(s, sys, now, down, at, k)];
            out.extend(phases(sys, down, k));
            out.push(super::rounds::fold(s, device, k));
            out
        }
        Tab::Machines => vec![machines(s, sys, width, down, at, k)],
        Tab::Fuel => vec![fuel(sys, now, width, down, at, k)],
        Tab::Reports => s
            .reports
            .iter()
            .map(|r| super::reports::view(r, k, device))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::system::{SYSTEM, TROUBLE};

    const NOW: i64 = 1_796_212_800_000;

    fn read(json: &str) -> client::System {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn vitals_name_one_or_two_machines_in_both_connection_states() {
        for (count, connected, expected) in [
            (1, 1, "1 machine connected"),
            (2, 2, "2 machines connected"),
            (1, 0, "0 of 1 machine connected"),
            (2, 1, "1 of 2 machines connected"),
        ] {
            let mut body: serde_json::Value = serde_json::from_str(SYSTEM).unwrap();
            let hosts = body["hosts"].as_array_mut().unwrap();
            hosts.truncate(count);
            for (index, host) in hosts.iter_mut().enumerate() {
                host["connected"] = (index < connected).into();
            }
            let (_, rt) = crate::ui::system_tests::system(&body.to_string(), crate::ui_tests::WIDE);
            let texts = crate::ui_tests::texts(&rt);
            assert!(texts.iter().any(|text| text == expected), "{texts:?}");
        }
    }

    #[test]
    fn asleep_machines_are_neither_missing_nor_faults() {
        let mut body: serde_json::Value = serde_json::from_str(TROUBLE).unwrap();
        let host = &mut body["hosts"][1];
        let name = host["name"].as_str().unwrap().to_owned();
        host["connected"] = false.into();
        host["past"] = serde_json::json!(["disk"]);
        host["rental"] = serde_json::json!({"state": "asleep", "spent_usd": 5.0, "limit_usd": 40.0, "disk_kept_until": null});
        let sys: client::System = serde_json::from_value(body.clone()).unwrap();
        let rows = trouble(&sys, NOW);
        assert!(!rows.iter().any(|r| r.says.contains(&name)), "{name}");
        let (_, rt) = crate::ui::system_tests::system(&body.to_string(), crate::ui_tests::WIDE);
        let texts = crate::ui_tests::texts(&rt);
        assert!(
            texts.iter().any(|text| text == "1 machine connected"),
            "{texts:?}"
        );
        body["hosts"][1]["rental"]["state"] = "waking".into();
        body["hosts"][1]["past"] = serde_json::json!([]);
        let sys: client::System = serde_json::from_value(body.clone()).unwrap();
        assert!(
            !trouble(&sys, NOW)
                .iter()
                .any(|r| r.says.contains("not connected") && r.says.contains(&name))
        );
        let (_, rt) = crate::ui::system_tests::system(&body.to_string(), crate::ui_tests::WIDE);
        let elements = crate::ui_tests::on_screen(&rt);
        let text = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("1 of 2 machines connected"))
            .unwrap();
        let [x, y, _, h] = text.rect;
        assert!(
            elements.iter().any(|e| {
                let [mx, my, mw, mh] = e.rect;
                e.label.as_deref() == Some("Fine")
                    && mx + mw <= x
                    && x - (mx + mw) < 8.0
                    && my < y + h
                    && my + mh > y
            }),
            "waking host must not make the connection mark a fault"
        );
    }

    #[test]
    fn work_shows_rental_waits_in_plain_words() {
        let mut body: serde_json::Value = serde_json::from_str(SYSTEM).unwrap();
        body["waiting"][3]["why"] =
            serde_json::json!({"reason":"host_waking", "cause":"setup", "host":"box"});
        body["waiting"][4]["why"] =
            serde_json::json!({"reason":"host_spend", "cause":"limit", "host":"box"});
        let (_, mut rt) = crate::ui::system_tests::system(&body.to_string(), crate::ui_tests::WIDE);
        crate::ui::system_tests::tab(&mut rt, "work");
        crate::ui::system_tests::click(&mut rt, "work-waiting");
        let shown = crate::ui_tests::texts(&rt);
        assert!(
            shown
                .iter()
                .any(|s| s == "Waiting for box to finish setup."),
            "{shown:?}"
        );
        assert!(
            shown.iter().any(|s| s
                == "Waiting for box: its monthly spending limit does not leave enough to run."),
            "{shown:?}"
        );
    }

    #[test]
    fn rented_machine_cards_show_state_spending_and_retention() {
        use crate::ui_tests::{PHONE, WIDE, compare, texts};
        for (state, connected, spent, expected) in [
            (
                "asleep",
                false,
                Some(39.0),
                "$39.00 spent of $40.00 this month · Disk kept until 2027-01-15",
            ),
            (
                "waking",
                false,
                Some(40.0),
                "$40.00 spent of $40.00 this month · Disk kept until 2027-01-15",
            ),
            (
                "up",
                true,
                None,
                "Cost not known of $40.00 this month · Disk kept until 2027-01-15",
            ),
        ] {
            for (size, device) in [(PHONE, "phone"), (WIDE, "desktop")] {
                let mut body: serde_json::Value = serde_json::from_str(SYSTEM).unwrap();
                body["hosts"].as_array_mut().unwrap().truncate(1);
                body["hosts"][0]["connected"] = connected.into();
                body["hosts"][0]["rental"] = serde_json::json!({"state": state, "spent_usd": spent, "limit_usd": 40.0, "disk_kept_until": "2027-01-15"});
                for dark in [false, true] {
                    let (_, mut rt) = crate::ui::system_tests::system(&body.to_string(), size);
                    rt.set_system_dark(dark);
                    crate::ui::system_tests::tab(&mut rt, "machines");
                    rt.update(|_, tx| tx.scroll_into_view_in("system-list", "machine-box"));
                    rt.frame(1.0 / 60.0);
                    let shown = texts(&rt);
                    assert!(shown.iter().any(|t| t == state), "{state}: {shown:?}");
                    assert!(shown.iter().any(|t| t == expected), "{state}: {shown:?}");
                    if state == "asleep" {
                        compare(
                            &mut rt,
                            &format!(
                                "system-rented-{device}-{}",
                                if dark { "dark" } else { "light" }
                            ),
                        );
                    }
                }
            }
        }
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
