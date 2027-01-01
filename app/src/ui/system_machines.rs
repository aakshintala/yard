//! System's Machines tab as console-api.md's "System" draws it: one block per machine in one
//! column, its dots, gauges and worker, and the "Check times by repo" fold under them.

use rune::{El, col, el, row, text};
use rune_kit::Kit;

mod roles;

use super::State;
use super::system::System;
use super::system_page::{Mark, card_item, counted, mark, section, tickets};
use crate::client::system::{self as client, Host, MeanP90, MedianMax, RepoHost};

/// A block's label column, at the default text size.
const LABEL_W: f32 = 64.0;
/// A block's waiting column, at the default text size.
const WAIT_W: f32 = 80.0;
/// The least a row's value may have beside its label and waiting column, before the label takes
/// a line above them.
const VALUE_MIN: f32 = 64.0;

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

/// Disk or Memory's mark and "<n> GB free"; none when not known.
fn reading(h: &Host, disk: bool) -> Option<(Mark, String)> {
    let l = level(h, disk)?;
    Some((l.mark, format!("{} GB free", l.free_gb.round() as i64)))
}

/// What a machine's Disk or Memory reading comes to against its floor.
pub(super) struct Level {
    pub(crate) mark: Mark,
    pub(crate) free_gb: f64,
    pub(crate) floor_gb: f64,
}

/// Disk or Memory against the host's floor, bad past it and watch within twice it; none when not
/// known. The block and Overview's Machines line both read it.
pub(super) fn level(h: &Host, disk: bool) -> Option<Level> {
    let g = h.gauges.as_ref()?;
    let (free_gb, floor_gb) = if disk {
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
    let mark = match () {
        _ if past || free_gb < floor_gb => Mark::Bad,
        _ if free_gb < 2.0 * floor_gb => Mark::Watch,
        _ => Mark::Good,
    };
    Some(Level {
        mark,
        free_gb,
        floor_gb,
    })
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

/// The worker's row, drawn only when its version differs from `yardd`'s or it has trouble: a
/// token that wants seeing to, a machine that serves none of a repo, or a refused register. None
/// otherwise.
fn worker(h: &Host, yard: Option<&str>, k: &Kit) -> Option<El> {
    let differs = matches!((&h.worker, yard), (Some(w), Some(v)) if w.version != v);
    let token = token(h);
    let refused = h.worker.as_ref().and_then(|w| w.refused.as_deref());
    if !differs && token.is_none() && h.serves_none.is_none() && refused.is_none() {
        return None;
    }
    let mut out = col().gap(2.0).child(match version(h) {
        Some(v) => text(v).font(k.ty.small).color(k.c.text_muted).wrap(),
        None => text("not known").font(k.ty.small).color(k.c.text_faint),
    });
    if let Some((m, words)) = token {
        out = out.child(card_item(m, words, k));
    }
    if let Some(words) = &h.serves_none {
        out = out.child(card_item(Mark::Bad, words.clone(), k));
    }
    if let Some(why) = refused {
        out = out.child(card_item(Mark::Bad, format!("worker refused: {why}"), k));
    }
    Some(out)
}

/// A block's row: its label in a fixed-width column, the value wrapping to its right and the
/// waiting column at the row's right. Where those do not fit side by side the label takes a line
/// above the value, `holds_wait` keeping a line for the wait, empty while nothing waits. Which of
/// the two is decided by the widths alone, so the waits coming and going change no row.
fn line(
    key: String,
    words: &str,
    value: El,
    waiting: u32,
    holds_wait: bool,
    stacked: bool,
    k: &Kit,
) -> El {
    let key = format!("{key}-row-{}", words.to_lowercase());
    let label = text(words.to_owned())
        .font(k.ty.small)
        .color(k.c.text_faint)
        .w(k.text_size(LABEL_W))
        .shrink_by(0.0);
    let value = col().grow(1.0).min_w(0.0).child(value.w_full());
    if !stacked {
        return row()
            .key(key)
            .w_full()
            .gap(8.0)
            .child(label)
            .child(value)
            .child(waits(waiting, k));
    }
    let mut out = col().key(key).w_full().gap(2.0).child(label).child(value);
    if holds_wait {
        out = out.child(
            text(if waiting > 0 {
                format!("+{waiting} waiting")
            } else {
                "\u{a0}".to_owned()
            })
            .font(k.ty.small)
            .color(k.c.warning.fg),
        );
    }
    out
}

/// One machine's block: its name and whether it is connected, then Lanes, Builds, Jobs, Disk,
/// Memory, when it has something to say Worker, and Roles. A machine not connected keeps its one
/// line, with the worker's row under it when that has something to say, and Roles: what was
/// running there may still be.
fn block(h: &Host, yard: Option<&str>, width: f32, k: &Kit) -> El {
    let key = format!("machine-{}", h.name);
    let name = text(h.shown().to_owned())
        .font(k.ty.ui_medium)
        .color(k.c.text_base)
        .wrap();
    let block = col()
        .key(key.clone())
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, k.c.border_muted);
    let stacked = k.text_size(LABEL_W) + k.text_size(WAIT_W) + 16.0 + VALUE_MIN > width - 26.0;
    let worker = worker(h, yard, k).map(|w| line(key.clone(), "Worker", w, 0, false, stacked, k));
    let head = row().w_full().gap(8.0).center_y().flex_wrap();
    let rental = h.rental.as_ref().map(|r| {
        let spent = r
            .spent_usd
            .map_or_else(|| "Cost not known".to_owned(), |n| format!("${n:.2} spent"));
        let mut words = format!("{spent} of ${:.2} this month", r.limit_usd);
        if let Some(date) = &r.disk_kept_until {
            words.push_str(&format!(" · Disk kept until {date}"));
        }
        text(words).font(k.ty.small).color(k.c.text_muted).wrap()
    });
    if h.asleep() || h.waking() {
        let state = if h.asleep() { "asleep" } else { "waking" };
        return block
            .child(
                head.child(name)
                    .child(text(state).font(k.ty.small).color(k.c.text_muted)),
            )
            .children(rental);
    }
    if !h.connected {
        let since = h
            .since
            .map_or(String::new(), |t| format!(" since {}", super::when(t)));
        let head = head.child(mark(Mark::Bad, k)).child(name).child(
            text(format!("not connected{since}"))
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap(),
        );
        return block
            .child(head)
            .children(rental)
            .children(worker)
            .child(line(key, "Roles", roles::value(h, k), 0, false, stacked, k));
    }
    let head = head.child(name).child(
        text(if h.rental.is_some() {
            "up"
        } else {
            "connected"
        })
        .font(k.ty.small)
        .color(k.c.text_muted),
    );
    let dot = |what: &str, used, limit, waiting, unit: &str| {
        dots(format!("{key}-{what}"), used, limit, waiting, unit, k)
    };
    let jobs = match h.jobs {
        Some(cap) => dot("jobs", h.jobs_busy, cap, h.waiting.jobs, "job slot"),
        None => text(format!("{} running, no cap", h.jobs_busy))
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap(),
    };
    let mut lanes = dot("lanes", h.lanes_busy, h.lanes, h.waiting.lanes, "lane");
    if h.lanes_at_merge > 0 {
        lanes = col().w_full().gap(2.0).child(lanes).child(
            text(format!("{} waiting to merge", h.lanes_at_merge))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let rows = [
        ("Lanes", lanes, h.waiting.lanes),
        (
            "Builds",
            dot("builds", h.builds_busy, h.builds, h.waiting.builds, "build"),
            h.waiting.builds,
        ),
        ("Jobs", jobs, h.waiting.jobs),
        ("Disk", gauge(h, true, k), 0),
        ("Memory", gauge(h, false, k), 0),
    ];
    let mut out = block.child(head).children(rental);
    for (i, (words, value, waiting)) in rows.into_iter().enumerate() {
        out = out.child(line(key.clone(), words, value, waiting, i < 3, stacked, k));
    }
    out.children(worker)
        .child(line(key, "Roles", roles::value(h, k), 0, false, stacked, k))
}

/// Machines: a block per machine in one column, `width` wide, then the check times fold.
pub(super) fn machines(
    s: &System,
    sys: &client::System,
    width: f32,
    down: Option<i64>,
    at: i64,
    k: &Kit,
) -> El {
    let mut body = col().w_full().gap(12.0);
    for h in &sys.hosts {
        body = body.child(block(h, sys.version.as_deref(), width, k));
    }
    if sys.hosts.is_empty() {
        body = body.child(
            text("No machines.")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    body = body.child(check_times(s, &sys.repo_hosts, k));
    let n = sys.hosts.iter().filter(|h| !h.asleep()).count();
    let on = sys
        .hosts
        .iter()
        .filter(|h| h.connected && !h.asleep())
        .count();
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

/// A row that opens and shuts: its words, and the arrow that says which it is.
fn disclosure(key: String, label: String, open: bool, words: El, k: &Kit) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(32.0)
        .gap(6.0)
        .center_y()
        .role("button")
        .label(label)
        .expanded(open)
        .child(words)
        .child(crate::ui::icons::fold(open, k.ty.ui.size, k.c.text_faint))
}

/// "Check times by repo": its row, and while open one row per repo and machine.
fn check_times(s: &System, entries: &[RepoHost], k: &Kit) -> El {
    let open = s.kept.checks_open;
    let words = text("Check times by repo")
        .font(k.ty.body_medium)
        .color(k.c.text_base)
        .wrap()
        .shrink()
        .min_w(0.0);
    let head = disclosure(
        "check-times-fold".into(),
        "Check times by repo".into(),
        open,
        words,
        k,
    )
    .on_press(super::system_tabs::toggle_checks);
    let mut out = col().key("check-times").w_full().gap(8.0).child(head);
    if !open {
        return out;
    }
    if entries.is_empty() {
        return out.child(
            text("No checks in the last 7 days")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    for e in entries {
        out = out.child(entry(s, e, k));
    }
    out
}

/// One repo on one machine: its usual check time and slot wait, and, opened, every field.
fn entry(s: &System, e: &RepoHost, k: &Kit) -> El {
    let id = (e.repo.clone(), e.host.clone());
    let open = s.checks_rows.contains(&id);
    let name = format!("{} on {}", e.repo, e.host);
    let mut said = Vec::new();
    if let Some((median, p90)) = e.check_minutes.as_ref().and_then(|c| c.median.zip(c.p90)) {
        said.push(format!("check {median} / {p90} min"));
    }
    if let Some(w) = &e.slot_wait_minutes {
        said.push(format!("slot wait {} / {} min", w.median, w.p90));
    }
    let mut words = col()
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(name.clone()).font(k.ty.ui).color(k.c.text_base).wrap());
    let mut line = row().gap(10.0).flex_wrap();
    for part in &said {
        line = line.child(
            text(part.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    if !said.is_empty() {
        words = words.child(line);
    }
    let key = format!("check-times-{}-{}", e.repo, e.host);
    let label = std::iter::once(name)
        .chain(said)
        .collect::<Vec<_>>()
        .join(", ");
    let head = disclosure(key.clone(), label, open, words, k).on_press(move |st: &mut State| {
        if let Some(s) = super::system::find(st) {
            match s.checks_rows.iter().position(|r| *r == id) {
                Some(i) => {
                    s.checks_rows.remove(i);
                }
                None => s.checks_rows.push(id.clone()),
            }
        }
    });
    let mut out = col().w_full().gap(4.0).child(head);
    if open {
        let mut fields = col()
            .key(format!("{key}-fields"))
            .w_full()
            .gap(4.0)
            .pl(12.0);
        for (label, value) in fields_of(e) {
            fields = fields.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .flex_wrap()
                    .child(text(label).font(k.ty.small).color(k.c.text_faint).wrap())
                    .child(text(value).font(k.ty.small).color(k.c.text_base).wrap()),
            );
        }
        out = out.child(fields);
    }
    out
}

/// Every field of an entry as a label and a value, "–" for no data.
fn fields_of(e: &RepoHost) -> Vec<(&'static str, String)> {
    let or_dash = |v: Option<String>| v.unwrap_or_else(|| "–".to_owned());
    let most =
        |p: &Option<MedianMax>| or_dash(p.as_ref().map(|p| format!("{} / {}", p.median, p.max)));
    let checks =
        |p: &Option<MeanP90>| or_dash(p.as_ref().map(|p| format!("{} / {}", p.mean, p.p90)));
    let times = |median: Option<f64>, p90: Option<f64>| {
        or_dash(median.zip(p90).map(|(m, p)| format!("{m} / {p}")))
    };
    let check = e.check_minutes.as_ref();
    let dirs: Vec<String> = e
        .slot_dir_gb
        .iter()
        .map(|d| format!("{} {}", d.dir, d.gb))
        .collect();
    vec![
        ("Repo", e.repo.clone()),
        ("Machine", e.host.clone()),
        (
            "Checks per ticket (mean / p90)",
            checks(&e.checks_per_ticket),
        ),
        (
            "Check (median / p90, min)",
            times(check.and_then(|c| c.median), check.and_then(|c| c.p90)),
        ),
        (
            "Base run (median / p90, min)",
            times(
                check.and_then(|c| c.base_median),
                check.and_then(|c| c.base_p90),
            ),
        ),
        (
            "Slots busy (%)",
            or_dash(e.slot_busy_pct.map(|p| p.to_string())),
        ),
        (
            "Slot wait (median / p90, min)",
            times(
                e.slot_wait_minutes.as_ref().map(|w| w.median),
                e.slot_wait_minutes.as_ref().map(|w| w.p90),
            ),
        ),
        (
            "Peak memory (median / most, GB)",
            most(&e.build_peak_mem_gb),
        ),
        (
            "Slot directories (GB)",
            or_dash((!dirs.is_empty()).then(|| dirs.join(", "))),
        ),
        (
            "Job builds",
            or_dash(
                e.job_builds
                    .as_ref()
                    .map(|j| format!("{}, {} slot min", j.count, j.slot_minutes)),
            ),
        ),
        (
            "Stale-cache passes",
            or_dash(e.cache_suspect.map(|n| n.to_string())),
        ),
        (
            "Worktree builds (median / most, GB)",
            most(&e.worktree_build_gb),
        ),
        ("Test memory (median / most, GB)", most(&e.test_peak_mem_gb)),
        ("Test disk (median / most, GB)", most(&e.test_disk_gb)),
    ]
}
