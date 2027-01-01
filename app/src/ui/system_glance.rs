//! Overview's At a glance (console-api.md, "System", At a glance): a line each for Work, Machines
//! and Fuel, saying how each stands, and each opening its tab.

use std::cmp::Ordering;

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::system_fuel::{Runway, runway};
use super::system_machines::{Level, level};
use super::system_page::{Mark, Opens, counted, mark, opener, section};
use super::system_work::work_summary;
use crate::client::system::{self as client, Host};

/// How a part of a line is drawn: as the machine's block or the Fuel row draws the same state.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Plain,
    /// The block's Disk and Memory: a mark, the words in the text's own colour.
    Gauge(Mark),
    /// A machine not connected.
    Down,
    /// A subscription running out.
    RunsOut,
    /// A reading not known.
    Unknown,
}

struct Part {
    tone: Tone,
    words: String,
}

fn part(tone: Tone, words: String) -> Part {
    Part { tone, words }
}

/// ", and <n> more" for the `others`, or nothing.
fn more(others: usize) -> String {
    match others {
        0 => String::new(),
        n => format!(", and {n} more"),
    }
}

/// A connected machine's disk or memory past or near its limit.
struct Trouble<'a> {
    host: &'a str,
    disk: bool,
    level: Level,
}

impl Trouble<'_> {
    /// Past before near, then disk before memory, then the least left as a share of its limit,
    /// then the machine's name.
    fn order(&self, other: &Self) -> Ordering {
        let share = |t: &Self| t.level.free_gb / t.level.floor_gb;
        (self.level.mark, !self.disk)
            .cmp(&(other.level.mark, !other.disk))
            .then_with(|| share(self).total_cmp(&share(other)))
            .then_with(|| self.host.cmp(other.host))
    }
}

/// The worst disk or memory reading of `h` that is past or near its limit.
fn worst(h: &Host) -> Option<Trouble<'_>> {
    [true, false]
        .into_iter()
        .filter_map(|disk| {
            Some(Trouble {
                host: h.shown(),
                disk,
                level: level(h, disk)?,
            })
        })
        .filter(|t| t.level.mark != Mark::Good)
        .min_by(Trouble::order)
}

/// What the Machines line says after its lanes: a machine not connected, else the worst disk or
/// memory trouble, each with how many more machines are in trouble; else a machine with a reading
/// missing; else that all is fine.
fn machine_state(hosts: &[Host]) -> Part {
    let mut away: Vec<&str> = hosts
        .iter()
        .filter(|h| !h.connected && !h.asleep() && !h.waking())
        .map(|h| h.shown())
        .collect();
    away.sort_unstable();
    let on = || hosts.iter().filter(|h| h.connected && !h.asleep());
    let mut troubled: Vec<Trouble> = on().filter_map(worst).collect();
    troubled.sort_by(Trouble::order);
    let others = (away.len() + troubled.len()).saturating_sub(1);
    if let Some(name) = away.first() {
        return part(
            Tone::Down,
            format!("{name} isn't connected{}", more(others)),
        );
    }
    if let Some(t) = troubled.first() {
        let what = if t.disk { "disk" } else { "memory" };
        let free = t.level.free_gb.round() as i64;
        return part(
            Tone::Gauge(t.level.mark),
            format!("{}: {free} GB {what} free{}", t.host, more(others)),
        );
    }
    let mut unread: Vec<&str> = on()
        .filter(|h| level(h, true).is_none() || level(h, false).is_none())
        .map(|h| h.shown())
        .collect();
    unread.sort_unstable();
    match unread.first() {
        Some(name) => part(
            Tone::Unknown,
            format!("no reading from {name}{}", more(unread.len() - 1)),
        ),
        None => part(Tone::Plain, "disks and memory fine".to_owned()),
    }
}

/// The lanes in use on the connected machines, left out with none connected, then their state.
fn machine_line(hosts: &[Host]) -> Vec<Part> {
    if hosts.is_empty() {
        return vec![part(Tone::Plain, "No machines.".to_owned())];
    }
    let on: Vec<&Host> = hosts
        .iter()
        .filter(|h| h.connected && !h.asleep())
        .collect();
    let mut out = Vec::new();
    if !on.is_empty() {
        let busy: u32 = on.iter().map(|h| h.lanes_busy).sum();
        let lanes: u32 = on.iter().map(|h| h.lanes).sum();
        out.push(part(
            Tone::Plain,
            format!("{busy} of {} in use", counted(lanes, "lane")),
        ));
    }
    out.push(machine_state(hosts));
    out
}

/// How many subscriptions run out before their reset, as the Fuel heading counts them; with none,
/// how many cannot be told, and only with none of those that all last.
fn fuel_line(quota: &[client::Quota], now: i64) -> Part {
    let n = quota.len();
    if n == 0 {
        return part(Tone::Plain, "Not known".to_owned());
    }
    let runways: Vec<Runway> = quota.iter().map(|q| runway(q, now)).collect();
    let short = runways
        .iter()
        .filter(|r| matches!(r, Runway::RunsOut { .. }))
        .count();
    let unknown = runways.iter().filter(|r| **r == Runway::Unknown).count();
    match (short, unknown) {
        (0, 0) if n == 1 => part(Tone::Plain, "Lasts until it resets".to_owned()),
        (0, 0) => part(Tone::Plain, format!("All {n} last until they reset")),
        (0, u) => part(Tone::Plain, format!("no estimate for {u} of {n}")),
        (1, _) => part(Tone::RunsOut, format!("1 of {n} runs out before its reset")),
        (s, _) => part(
            Tone::RunsOut,
            format!("{s} of {n} run out before their reset"),
        ),
    }
}

/// A part's mark, where it has one, and its words, which wrap beside it.
fn drawn(p: Part, k: &Kit) -> El {
    let (m, ink) = match p.tone {
        Tone::Plain => (None, k.c.text_muted),
        Tone::Gauge(m) => (Some(m), k.c.text_base),
        Tone::Down => (Some(Mark::Bad), k.c.danger.fg),
        Tone::RunsOut => (Some(Mark::Watch), k.c.warning.fg),
        Tone::Unknown => (None, k.c.text_faint),
    };
    let words = text(p.words)
        .font(k.ty.small)
        .color(ink)
        .wrap()
        .shrink()
        .min_w(0.0);
    row()
        .gap(5.0)
        .center_y()
        .min_w(0.0)
        .children(m.map(|m| mark(m, k).shrink_by(0.0)))
        .child(words)
}

/// A glance row: the tab's name over its line. A press opens the tab.
fn line(key: &str, name: &str, section: &'static str, parts: Vec<Part>, k: &Kit) -> El {
    let said: Vec<&str> = parts.iter().map(|p| p.words.as_str()).collect();
    let label = format!("{name}, {}", said.join(", "));
    let mut value = row().w_full().gap(10.0).flex_wrap();
    for p in parts {
        value = value.child(drawn(p, k));
    }
    col()
        .key(key.to_owned())
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(2.0)
        .role("button")
        .label(label)
        .on_press(opener(Opens::Section(section)))
        .child(
            text(name.to_owned())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(value)
}

/// At a glance: Work, Machines and Fuel, "as of <time>" and dimmed while `yardd` is down.
pub(super) fn at_a_glance(sys: &client::System, now: i64, as_of: Option<i64>, k: &Kit) -> El {
    let card = col()
        .w_full()
        .radius(8.0)
        .border(1.0, k.c.border_muted)
        .child(line(
            "glance-work",
            "Work",
            "system-work",
            vec![part(Tone::Plain, work_summary(sys))],
            k,
        ))
        .child(line(
            "glance-machines",
            "Machines",
            "system-machines",
            machine_line(&sys.hosts),
            k,
        ))
        .child(line(
            "glance-fuel",
            "Fuel",
            "system-fuel",
            vec![fuel_line(&sys.quota, now)],
            k,
        ));
    section(
        "system-glance",
        "At a glance",
        String::new(),
        as_of,
        None,
        card,
        k,
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::fixtures::system::QUIET;

    const NOW: i64 = 1_796_212_800_000;
    const DAY: i64 = 86_400_000;

    /// The quiet read's two machines, `box` and `mac`, each with 500 GB of disk over a floor of
    /// 50 and 32 GB of memory over a floor of 3.2, then edited.
    fn hosts(edit: impl FnOnce(&mut Value)) -> Vec<Host> {
        let mut v: Value = serde_json::from_str(QUIET).unwrap();
        for h in v["hosts"].as_array_mut().unwrap() {
            h["connected"] = json!(true);
            h["past"] = json!([]);
            h["gauges"] = json!({
                "disks": [{"lanes": true, "free_gb": 500, "min_free_gb": 50}],
                "memory": {"avail_mb": 32768, "total_mb": 32768},
                "min_avail_mem_pct": 10.0,
            });
        }
        edit(&mut v["hosts"]);
        serde_json::from_value::<client::System>(v).unwrap().hosts
    }

    fn state(edit: impl FnOnce(&mut Value)) -> (Tone, String) {
        let p = machine_state(&hosts(edit));
        (p.tone, p.words)
    }

    fn disk(h: &mut Value, gb: u32) {
        h["gauges"]["disks"][0]["free_gb"] = json!(gb);
    }

    fn memory(h: &mut Value, gb: u32) {
        h["gauges"]["memory"]["avail_mb"] = json!(gb * 1024);
    }

    fn says(tone: Tone, words: &str) -> (Tone, String) {
        (tone, words.to_owned())
    }

    #[test]
    fn the_machines_line_says_fine_past_and_near() {
        assert_eq!(state(|_| {}), says(Tone::Plain, "disks and memory fine"));
        assert_eq!(
            state(|h| disk(&mut h[0], 12)),
            says(Tone::Gauge(Mark::Bad), "box: 12 GB disk free")
        );
        assert_eq!(
            state(|h| memory(&mut h[1], 5)),
            says(Tone::Gauge(Mark::Watch), "mac: 5 GB memory free")
        );
    }

    #[test]
    fn two_machines_in_trouble_say_the_worst_and_one_more() {
        let worst = |edit: fn(&mut Value)| state(edit).1;
        // Past before near, though the near one is a disk.
        assert_eq!(
            worst(|h| {
                disk(&mut h[0], 80);
                memory(&mut h[1], 1);
            }),
            "mac: 1 GB memory free, and 1 more"
        );
        // Disk before memory, a machine counted once.
        assert_eq!(
            worst(|h| {
                memory(&mut h[0], 1);
                disk(&mut h[1], 40);
                memory(&mut h[1], 1);
            }),
            "mac: 40 GB disk free, and 1 more"
        );
        // Then the least left as a share of the limit.
        assert_eq!(
            worst(|h| {
                disk(&mut h[0], 40);
                disk(&mut h[1], 10);
            }),
            "mac: 10 GB disk free, and 1 more"
        );
        // Then the name.
        assert_eq!(
            worst(|h| {
                disk(&mut h[0], 10);
                disk(&mut h[1], 10);
            }),
            "box: 10 GB disk free, and 1 more"
        );
    }

    #[test]
    fn a_machine_not_connected_comes_first_and_its_old_readings_are_not_used() {
        assert_eq!(
            state(|h| {
                h[1]["connected"] = json!(false);
                disk(&mut h[1], 1);
            }),
            says(Tone::Down, "mac isn't connected")
        );
        assert_eq!(
            state(|h| {
                h[1]["connected"] = json!(false);
                disk(&mut h[0], 1);
            }),
            says(Tone::Down, "mac isn't connected, and 1 more")
        );
    }

    #[test]
    fn a_machine_missing_a_reading_is_never_called_fine() {
        assert_eq!(
            state(|h| h[1]["gauges"] = Value::Null),
            says(Tone::Unknown, "no reading from mac")
        );
        assert_eq!(
            state(|h| {
                h[0]["gauges"] = Value::Null;
                h[1]["gauges"]["memory"] = Value::Null;
            }),
            says(Tone::Unknown, "no reading from box, and 1 more")
        );
        // Only a disk reading: fine is not said, and past its limit it is trouble.
        assert_eq!(
            state(|h| h[1]["gauges"]["memory"] = Value::Null).1,
            "no reading from mac"
        );
        assert_eq!(
            state(|h| {
                h[1]["gauges"]["memory"] = Value::Null;
                disk(&mut h[1], 12);
            }),
            says(Tone::Gauge(Mark::Bad), "mac: 12 GB disk free")
        );
    }

    #[test]
    fn lanes_count_the_connected_machines_only() {
        let line = |edit: fn(&mut Value)| {
            machine_line(&hosts(edit))
                .into_iter()
                .map(|p| p.words)
                .collect::<Vec<_>>()
        };
        fn lanes(h: &mut Value) {
            for (i, busy) in [(0, 3), (1, 1)] {
                h[i]["lanes"] = json!(4);
                h[i]["lanes_busy"] = json!(busy);
            }
        }
        assert_eq!(
            line(lanes),
            ["4 of 8 lanes in use", "disks and memory fine"]
        );
        assert_eq!(
            line(|h| {
                lanes(h);
                h[1]["connected"] = json!(false);
            }),
            ["3 of 4 lanes in use", "mac isn't connected"]
        );
        assert_eq!(
            line(|h| {
                h[0]["connected"] = json!(false);
                h[1]["connected"] = json!(false);
            }),
            ["box isn't connected, and 1 more"]
        );
        assert_eq!(line(|h| *h = json!([])), ["No machines."]);
    }

    /// Subscriptions that last, run out or cannot be told, by letter.
    fn fuel(kinds: &str) -> (Tone, String) {
        let quota: Vec<client::Quota> = kinds
            .chars()
            .map(|c| client::Quota {
                service: None,
                limit: None,
                name: c.to_string(),
                left: 50,
                reset: String::new(),
                rate: match c {
                    'l' => Some(1.0),
                    'r' => Some(40.0),
                    _ => None,
                },
                resets_at: Some(NOW + 3 * DAY),
                at_reset: match c {
                    'l' => Some(47),
                    'r' => Some(-70),
                    _ => None,
                },
                runs_out_at: (c == 'r').then_some(NOW + 5 * DAY / 4),
            })
            .collect();
        let p = fuel_line(&quota, NOW);
        (p.tone, p.words)
    }

    #[test]
    fn the_fuel_line_counts_what_runs_out_and_never_says_all_over_an_unknown() {
        for (kinds, tone, words) in [
            ("llll", Tone::Plain, "All 4 last until they reset"),
            ("l", Tone::Plain, "Lasts until it resets"),
            ("rlll", Tone::RunsOut, "1 of 4 runs out before its reset"),
            ("rrll", Tone::RunsOut, "2 of 4 run out before their reset"),
            ("ulll", Tone::Plain, "no estimate for 1 of 4"),
            ("urll", Tone::RunsOut, "1 of 4 runs out before its reset"),
            ("", Tone::Plain, "Not known"),
        ] {
            assert_eq!(fuel(kinds), says(tone, words), "{kinds}");
        }
    }
}
