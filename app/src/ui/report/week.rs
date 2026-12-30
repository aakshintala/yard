//! The week (console-api.md, "The week"; app.md, "Reports"), on System's Reports tab: the range, up to four sentences, a
//! chart per question with a bar per day, and the review findings by cause. A day's numbers show
//! in its chart's box while the pointer is over it on the Mac, or while it is held on iPhone;
//! otherwise the box holds the range's totals. Each day is one accessible element.

use rune::{Color, Drag, El, Phase, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Read, failed, weeks};
use crate::client::reports::{self, Day, Range};
use crate::ui::settings::heading;
use crate::ui::system_page::span;
use crate::ui::{Device, State};

/// The height of a chart's tallest bar.
const TALL: f32 = 96.0;

pub(in crate::ui) struct Week {
    pub(super) range: Range,
    pub(in crate::ui) repo: Option<String>,
    pub(in crate::ui) repos: Vec<String>,
    pub(in crate::ui) read: Read<Box<reports::Week>>,
    reading: bool,
    /// The day whose numbers a chart's box shows, while hovered or held.
    pub(super) shown: Option<(Chart, usize)>,
    /// The read whose answer this week takes: a read started before the owner left and came
    /// back, or chose another range, carries an older token and lands nowhere.
    pub(in crate::ui) token: u64,
}

/// A token no read has had, greater than every one before it.
pub(in crate::ui) fn fresh() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Week {
    pub(in crate::ui) fn new() -> Self {
        Week {
            range: Range::Week,
            repo: None,
            repos: Vec::new(),
            read: Read::Loading,
            reading: false,
            shown: None,
            token: fresh(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Chart {
    Flow,
    Parks,
    Spend,
}

impl Chart {
    fn key(self) -> &'static str {
        match self {
            Chart::Flow => "flow",
            Chart::Parks => "parks",
            Chart::Spend => "spend",
        }
    }
}

/// Reads `range` for the week holding `token`; the answer lands only on that week.
pub(in crate::ui) fn fetch(st: &mut State, range: Range, token: u64) {
    let Some(origin) = st.kept() else { return };
    let repo = weeks(st).find(|w| w.token == token).and_then(|w| {
        w.reading = true;
        w.repo.clone()
    });
    crate::ui::run(
        st,
        move |f| reports::week(f, &origin, range, repo.as_deref()),
        move |st, answer, _| land(st, token, answer),
    );
}

/// Takes an answer into the week that asked for it, if that week still waits for it.
pub(super) fn land(
    st: &mut State,
    token: u64,
    answer: Result<reports::Week, crate::client::ReadError>,
) {
    for w in weeks(st) {
        if w.token == token {
            w.reading = false;
            if let Ok(r) = &answer {
                w.repos = r.repos.clone();
            }
            w.read = match (&answer, &w.read) {
                (Ok(r), _) => Read::Ready(Box::new(r.clone())),
                // A read again that fails leaves what is drawn.
                (Err(_), Read::Ready(_)) => continue,
                (Err(_), _) => Read::Failed,
            };
        }
    }
}

/// Reads each open, read week again on the page's schedule.
pub(super) fn again(st: &mut State) -> bool {
    let open: Vec<(Range, u64)> = weeks(st)
        .filter(|w| !w.reading)
        .map(|w| (w.range, w.token))
        .collect();
    for (range, token) in &open {
        fetch(st, *range, *token);
    }
    !open.is_empty()
}

pub(in crate::ui) fn choose_repo(st: &mut State, repo: Option<String>) {
    let token = fresh();
    let mut range = Range::Week;
    for w in weeks(st) {
        w.repo = repo.clone();
        range = w.range;
        w.read = Read::Loading;
        w.shown = None;
        w.token = token;
    }
    if matches!(st.top(), crate::ui::Screen::Report(r) if repo.as_deref().is_some_and(|name| name != r.standing.repo))
    {
        crate::ui::back(st);
    }
    fetch(st, range, token);
}

fn choose(st: &mut State, range: Range) {
    let token = fresh();
    for w in weeks(st) {
        w.range = range;
        w.read = Read::Loading;
        w.shown = None;
        w.token = token;
    }
    fetch(st, range, token);
}

/// Clears the day `chart`'s box shows.
fn clear(st: &mut State, chart: Chart) {
    for w in weeks(st) {
        if w.shown.is_some_and(|(c, _)| c == chart) {
            w.shown = None;
        }
    }
}

/// Shows `day` of `chart` in its box, or, with `on` false, clears it if it is still shown.
fn show(st: &mut State, chart: Chart, day: usize, on: bool) {
    for w in weeks(st) {
        if on {
            w.shown = Some((chart, day));
        } else if w.shown == Some((chart, day)) {
            w.shown = None;
        }
    }
}

/// "this week", "in the last 30 days", "in the last 90 days".
fn over(range: Range) -> &'static str {
    match range {
        Range::Week => "this week",
        Range::Days30 => "in the last 30 days",
        Range::Days90 => "in the last 90 days",
    }
}

/// A park's cause as the page names it (mocks/mac/mock-reports.html).
pub(super) fn cause(c: &str) -> String {
    match c {
        "questions" => "Builder questions".into(),
        "job_failed" => "Failed jobs".into(),
        "merge_conflict" => "Conflicts with main".into(),
        "finding_stuck" => "Stuck findings".into(),
        "spec_gap" => "Gaps in the spec".into(),
        "round_limit" => "Round limit reached".into(),
        "" => "No cause".into(),
        c => capital(&c.replace('_', " ")),
    }
}

fn lower(words: &str) -> String {
    let mut cs = words.chars();
    cs.next()
        .map(|f| f.to_lowercase().chain(cs).collect())
        .unwrap_or_default()
}

fn capital(words: &str) -> String {
    let mut cs = words.chars();
    cs.next()
        .map(|f| f.to_uppercase().chain(cs).collect())
        .unwrap_or_default()
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn dollars(usd: f64) -> String {
    format!("${usd:.2}")
}

/// Each cause's parks over the range, largest first, ties by name.
fn park_totals(days: &[Day]) -> Vec<(String, u32)> {
    let mut all = std::collections::BTreeMap::<&str, u32>::new();
    for d in days {
        for (c, n) in &d.parks {
            *all.entry(c).or_default() += n;
        }
    }
    let mut out: Vec<_> = all.into_iter().map(|(c, n)| (c.to_owned(), n)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// Up to four sentences, as System opens (console-api.md, "The week").
pub(super) fn sentences(w: &reports::Week, range: Range) -> Vec<String> {
    let merged: u32 = w.days.iter().map(|d| d.merged).sum();
    let filed: u32 = w.days.iter().map(|d| d.filed).sum();
    let list = match filed.cmp(&merged) {
        std::cmp::Ordering::Greater => format!("the open list grew by {}", filed - merged),
        std::cmp::Ordering::Less => format!("the open list fell by {}", merged - filed),
        std::cmp::Ordering::Equal => "the open list stayed the same".into(),
    };
    let mut out = vec![format!(
        "{merged} merged and {filed} filed {}; {list}.",
        over(range)
    )];
    let hours = |h: f64| span((h * 3_600_000.0) as i64);
    match (w.lead_time.median_hours, w.lead_time.p90_hours) {
        (Some(m), Some(p)) => out.push(format!(
            "From filed to merged took {} at the median, and {} for one in ten.",
            hours(m),
            hours(p)
        )),
        (Some(m), None) => out.push(format!(
            "From filed to merged took {} at the median.",
            hours(m)
        )),
        _ => {}
    }
    let causes = park_totals(&w.days);
    let parks: u32 = causes.iter().map(|(_, n)| n).sum();
    if parks == 0 {
        out.push("No parks.".into());
    } else {
        let mut s = plural(parks, "park", "parks");
        if merged > 0 {
            s.push_str(&format!(", {:.1} a merge", parks as f64 / merged as f64));
        }
        let top: Vec<String> = causes
            .iter()
            .take(2)
            .map(|(c, _)| lower(&cause(c)))
            .collect();
        s.push_str(&format!("; most from {}.", top.join(" and ")));
        out.push(s);
    }
    let spend: f64 = w.days.iter().map(|d| d.spend_usd).sum();
    let mut s = format!("{} spent", dollars(spend));
    if w.jobs_without_cost > 0 {
        let n = w.jobs_without_cost;
        let have = if n == 1 { "job has" } else { "jobs have" };
        s.push_str(&format!("; {n} {have} no cost recorded"));
    }
    s.push('.');
    out.push(s);
    out
}

/// "Thu 26 Nov" from "2026-11-26"; the text as given when it is not a date.
pub(super) fn date(day: &str) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = day.splitn(3, '-').map(str::parse::<i64>);
    let (Some(Ok(y)), Some(Ok(m)), Some(Ok(d))) = (parts.next(), parts.next(), parts.next()) else {
        return day.to_owned();
    };
    if !(1..=12).contains(&m) {
        return day.to_owned();
    }
    // Days since 1970-01-01 (a Thursday), by Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    format!(
        "{} {d} {}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(m - 1) as usize]
    )
}

/// A chart's series: a name, a colour and a value per day.
struct Series {
    name: String,
    color: Color,
    values: Vec<f64>,
}

struct Plot {
    chart: Chart,
    title: &'static str,
    series: Vec<Series>,
    stacked: bool,
    /// A value as its bar and its box say it.
    value: fn(f64) -> String,
}

fn count(v: f64) -> String {
    format!("{}", v as i64)
}

fn whole_dollars(v: f64) -> String {
    format!("${}", v.round() as i64)
}

fn plots(w: &reports::Week, k: &Kit) -> Vec<Plot> {
    let per = |f: &dyn Fn(&Day) -> f64| w.days.iter().map(f).collect::<Vec<_>>();
    let flow = Plot {
        chart: Chart::Flow,
        title: "Merged and filed",
        series: vec![
            Series {
                name: "Merged".into(),
                color: k.c.success.fg,
                values: per(&|d| d.merged as f64),
            },
            Series {
                name: "Filed".into(),
                color: k.c.text_faint,
                values: per(&|d| d.filed as f64),
            },
        ],
        stacked: false,
        value: count,
    };
    let totals = park_totals(&w.days);
    let named: Vec<&str> = totals.iter().take(4).map(|(c, _)| c.as_str()).collect();
    let colors = [k.c.info.fg, k.c.danger.fg, k.c.warning.fg, k.c.text_accent];
    let mut series: Vec<Series> = named
        .iter()
        .zip(colors)
        .map(|(c, color)| Series {
            name: cause(c),
            color,
            values: per(&|d| d.parks.get(*c).copied().unwrap_or(0) as f64),
        })
        .collect();
    let rest = per(&|d| {
        d.parks
            .iter()
            .filter(|(c, _)| !named.contains(&c.as_str()))
            .map(|(_, n)| *n as f64)
            .sum()
    });
    if rest.iter().any(|v| *v > 0.0) {
        series.push(Series {
            name: "Other".into(),
            color: k.c.border_strong,
            values: rest,
        });
    }
    let parks = Plot {
        chart: Chart::Parks,
        title: "Parks, by cause",
        series,
        stacked: true,
        value: count,
    };
    let has_kinds = w.days.iter().any(|d| d.spend_by_kind.is_some());
    let names = ["Build", "Fix", "Review", "Prepare", "Roles", "Other"];
    let colors = [
        k.c.success.fg,
        k.c.danger.fg,
        k.c.info.fg,
        k.c.warning.fg,
        k.c.text_accent,
        k.c.text_faint,
    ];
    let series = if has_kinds {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| Series {
                name: (*name).into(),
                color: colors[i],
                values: per(&|d| d.spend_by_kind.as_ref().map_or(0.0, |s| s.values()[i])),
            })
            .collect()
    } else {
        vec![Series {
            name: "Spend".into(),
            color: k.c.text_accent,
            values: per(&|d| d.spend_usd),
        }]
    };
    let spend = Plot {
        chart: Chart::Spend,
        title: "Spend",
        series,
        stacked: has_kinds,
        value: whole_dollars,
    };
    vec![flow, parks, spend]
}

/// One day's numbers, or the range's when `day` is `None`: "2 merged, 7 filed".
fn numbers(p: &Plot, day: Option<usize>) -> String {
    let of = |s: &Series| match day {
        Some(i) => s.values.get(i).copied().unwrap_or(0.0),
        None => s.values.iter().sum(),
    };
    match p.chart {
        Chart::Flow => format!("{} merged, {} filed", of(&p.series[0]), of(&p.series[1])),
        Chart::Spend => {
            let total: f64 = p.series.iter().map(of).sum();
            let each: Vec<_> = p
                .series
                .iter()
                .filter(|s| p.stacked && of(s) > 0.0)
                .map(|s| format!("{} {}", s.name, dollars(of(s))))
                .collect();
            if each.is_empty() {
                format!("{} spent", dollars(total))
            } else {
                format!("{} spent: {}", dollars(total), each.join(", "))
            }
        }
        Chart::Parks => {
            let all: f64 = p.series.iter().map(of).sum();
            if all == 0.0 {
                return "No parks".into();
            }
            let each: Vec<String> = p
                .series
                .iter()
                .filter(|s| of(s) > 0.0)
                .map(|s| format!("{} {}", lower(&s.name), of(s)))
                .collect();
            format!(
                "{}: {}",
                plural(all as u32, "park", "parks"),
                each.join(", ")
            )
        }
    }
}

fn legend(p: &Plot, k: &Kit) -> El {
    let mut out = row().w_full().px(16.0).gap(12.0).flex_wrap().a11y_hidden();
    for s in &p.series {
        out = out.child(
            row()
                .gap(5.0)
                .center_y()
                .child(el().w(10.0).h(10.0).radius(2.0).fill(s.color))
                .child(text(s.name.clone()).font(k.ty.small).color(k.c.text_muted)),
        );
    }
    out
}

/// How a chart's bars are drawn: the tallest day's total, and whether each bar carries its value.
#[derive(Clone, Copy)]
struct Scale {
    top: f64,
    values: bool,
}

/// One day of a chart: its bars, their values when `values` is set, and the hover or hold that
/// shows its numbers. It is one accessible element, read as its date and numbers.
fn slot(p: &Plot, i: usize, day: &Day, scale: Scale, shown: bool, k: &Kit, device: &Device) -> El {
    let Scale { top, values } = scale;
    let at = |v: f64| {
        if top > 0.0 {
            (v / top) as f32 * TALL
        } else {
            0.0
        }
    };
    let ink = |s: &Series| s.values.get(i).copied().unwrap_or(0.0);
    let mut out = col()
        .key(format!("{}-day-{i}", p.chart.key()))
        .grow(1.0)
        .min_w(0.0)
        .h(TALL + if values { 16.0 } else { 0.0 })
        .justify_end()
        .role("img")
        .label(format!("{}: {}", date(&day.day), numbers(p, Some(i))));
    if shown {
        out = out.fill(k.c.surface_hover);
    }
    let label = |j: usize, v: f64| {
        text((p.value)(v))
            .key(format!("{}-value-{i}-{j}", p.chart.key()))
            .font(k.ty.small)
            .color(k.c.text_muted)
            .w_full()
            .truncate()
    };
    let inner = if p.stacked {
        let total: f64 = p.series.iter().map(ink).sum();
        let mut bar = col().w_full();
        for s in p.series.iter().rev() {
            bar = bar.child(el().w_full().h(at(ink(s))).fill(s.color));
        }
        let mut c = col().w_full();
        if values {
            c = c.child(label(0, total));
        }
        c.child(bar)
    } else {
        let mut bars = row().w_full().gap(1.0).items_end();
        let mut tags = row().w_full().gap(1.0);
        for (j, s) in p.series.iter().enumerate() {
            bars = bars.child(el().grow(1.0).min_w(0.0).h(at(ink(s))).fill(s.color));
            tags = tags.child(col().grow(1.0).min_w(0.0).child(label(j, ink(s))));
        }
        let mut c = col().w_full();
        if values {
            c = c.child(tags);
        }
        c.child(bars)
    };
    out = out.child(inner.a11y_hidden());
    let chart = p.chart;
    // On iPhone the hold is on the row of days, which picks the day under the finger: a day of
    // 90 is about 3 points wide, too narrow to hold on its own.
    if device.phone {
        out
    } else {
        out.on_hover_change(move |st: &mut State, inside, _| show(st, chart, i, inside))
    }
}

/// A labelled day: its index, and each labelled series' value as (series, text).
type Line = (usize, Vec<(usize, String)>);

/// The width of the row of days a chart draws: the pane it is in, held to the report's content
/// width (`MOST`), less the row's padding.
pub(super) fn row_width(device: &Device) -> f32 {
    (device.pane[0].min(super::MOST) - 2.0 * SIDE).max(1.0)
}

/// A text's width, about, as drawn small at the current text size: `per` points a character.
fn text_width(t: &str, per: f32, k: &Kit) -> f32 {
    t.chars().count() as f32 * per * k.text_scale()
}

/// How many bars a day holds side by side: one, when they are stacked.
fn across(p: &Plot) -> usize {
    if p.stacked { 1 } else { p.series.len().max(1) }
}

/// How a chart says its values (D-796-3). This week: every bar's, inline above its bar when they fit
/// their bars, else each on a line of its own above the bars. With 30 and 90 days: the highest
/// bar's and the latest day's alone, each on a line of its own. Returns whether they are inline,
/// and the lines to draw above the bars otherwise.
fn values(
    p: &Plot,
    w: &reports::Week,
    range: Range,
    k: &Kit,
    device: &Device,
) -> (bool, Vec<Line>) {
    let n = w.days.len();
    let at = |s: &Series, i: usize| s.values.get(i).copied().unwrap_or(0.0);
    let each = |i: usize| -> Vec<(usize, String)> {
        if p.stacked {
            let total: f64 = p.series.iter().map(|s| at(s, i)).sum();
            vec![(0, (p.value)(total))]
        } else {
            p.series
                .iter()
                .enumerate()
                .map(|(j, s)| (j, (p.value)(at(s, i))))
                .collect()
        }
    };
    let lines: Vec<Line> = if range == Range::Week {
        (0..n).map(|i| (i, each(i))).collect()
    } else {
        // The highest bar: a day's total when stacked, else the one series' value on one day.
        let mut high = (0, 0, f64::MIN);
        for i in 0..n {
            if p.stacked {
                let total: f64 = p.series.iter().map(|s| at(s, i)).sum();
                if total > high.2 {
                    high = (i, 0, total);
                }
            } else {
                for (j, s) in p.series.iter().enumerate() {
                    if at(s, i) > high.2 {
                        high = (i, j, at(s, i));
                    }
                }
            }
        }
        let mut out = Vec::new();
        if n > 0 {
            if high.0 == n - 1 {
                out.push((n - 1, each(n - 1)));
            } else {
                out.push((high.0, vec![(high.1, (p.value)(high.2))]));
                out.push((n - 1, each(n - 1)));
            }
        }
        out
    };
    if range == Range::Week {
        let bar = row_width(device) / n.max(1) as f32 / across(p) as f32;
        let widest = lines
            .iter()
            .flat_map(|(_, v)| v.iter())
            .map(|(_, t)| text_width(t, 7.5, k))
            .fold(0.0, f32::max);
        if widest * 1.1 <= bar {
            return (true, Vec::new());
        }
    }
    (false, lines)
}

/// Where series `j` of day `day` has its bar in a row `w` wide holding `n` days of `m` bars each:
/// its start and its width, as `plot` lays them out.
pub(super) fn bar_at(w: f32, n: usize, day: usize, j: usize, m: usize) -> (f32, f32) {
    let gap = if n > 31 { 1.0 } else { 3.0 };
    let slot = (w - (n.max(1) - 1) as f32 * gap) / n.max(1) as f32;
    let bar = (slot - (m - 1) as f32) / m as f32;
    (day as f32 * (slot + gap) + j as f32 * (bar + 1.0), bar)
}

/// One labelled day's values, each on a line of its own, each centred over its own bar: the text
/// keeps its width, so it may run into the gap between bars. A label that would pass the chart's
/// start or end is flush with that edge instead, so it stays inside the chart.
fn value_line(
    p: &Plot,
    day: usize,
    values: &[(usize, String)],
    n: usize,
    k: &Kit,
    device: &Device,
) -> El {
    let (w, m) = (row_width(device), across(p));
    let mut out = col().w_full();
    for (j, v) in values {
        let (x, bar) = bar_at(w, n, day, *j, m);
        let half = text_width(v, 6.5, k) / 2.0;
        let t = text(v.clone())
            .key(format!("{}-value-{day}-{j}", p.chart.key()))
            .font(k.ty.small)
            .color(k.c.text_muted);
        let line = row().w_full().px(SIDE);
        let line = if x + bar / 2.0 - half <= 0.0 {
            line.child(t)
        } else if x + bar / 2.0 + half >= w {
            line.child(el().grow(1.0)).child(t)
        } else {
            line.child(el().w(x))
                .child(row().w(bar).justify_center().child(t))
        };
        out = out.child(line.a11y_hidden());
    }
    out
}

/// The side padding of a chart's row of days.
const SIDE: f32 = 16.0;

/// The day under `x` in a row `w` points wide holding `n` days between its side padding.
pub(super) fn day_at(x: f32, w: f32, n: usize) -> usize {
    let span = (w - 2.0 * SIDE).max(1.0);
    (((x - SIDE) / span * n as f32).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

fn plot(p: &Plot, w: &reports::Week, week: &Week, k: &Kit, device: &Device) -> El {
    let top = (0..w.days.len())
        .map(|i| {
            let v = p
                .series
                .iter()
                .map(|s| s.values.get(i).copied().unwrap_or(0.0));
            if p.stacked {
                v.sum()
            } else {
                v.fold(0.0, f64::max)
            }
        })
        .fold(0.0, f64::max);
    let shown = match week.shown {
        Some((c, i)) if c == p.chart && i < w.days.len() => Some(i),
        _ => None,
    };
    let said = match shown {
        Some(i) => format!("{}: {}", date(&w.days[i].day), numbers(p, Some(i))),
        None => {
            let mut s = week.range.name().to_owned();
            s = format!("{s}: {}", numbers(p, None));
            s
        }
    };
    let mut out = col()
        .key(format!("chart-{}", p.chart.key()))
        .w_full()
        .gap(6.0)
        .child(heading(p.title, k));
    if p.series.len() > 1 {
        out = out.child(legend(p, k));
    }
    out = out.child(
        text(said)
            .key(format!("chart-{}-box", p.chart.key()))
            .font(k.ty.small_medium)
            .color(k.c.text_base)
            .px(16.0)
            .w_full()
            .wrap(),
    );
    let gap = if w.days.len() > 31 { 1.0 } else { 3.0 };
    // A phone's day is too narrow for its value and weekday at a larger text size: the foot gives
    // the first and last dates, and holding a day reads the rest.
    let tags = week.range == Range::Week && !(device.phone && k.text_scale() > 1.0);
    let (inline, lines) = values(p, w, week.range, k, device);
    for (day, v) in &lines {
        out = out.child(value_line(p, *day, v, w.days.len(), k, device));
    }
    let mut bars = row().w_full().px(SIDE).gap(gap).items_end();
    for (i, d) in w.days.iter().enumerate() {
        bars = bars.child(slot(
            p,
            i,
            d,
            Scale {
                top,
                values: inline,
            },
            shown == Some(i),
            k,
            device,
        ));
    }
    if device.phone {
        let (chart, n) = (p.chart, w.days.len());
        bars = bars.on_long_press_drag(move |st: &mut State, d: &mut Drag, _| match d.phase {
            Phase::Down | Phase::Move => show(st, chart, day_at(d.x, d.w, n), true),
            Phase::Up => clear(st, chart),
        });
    }
    out = out.child(bars);
    let foot = if tags {
        let mut r = row().w_full().px(16.0).gap(gap);
        for d in &w.days {
            let short = date(&d.day)
                .split(' ')
                .next()
                .unwrap_or_default()
                .to_owned();
            r = r.child(
                text(short)
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        }
        r
    } else {
        let end = |d: Option<&Day>| d.map(|d| date(&d.day)).unwrap_or_default();
        row()
            .w_full()
            .px(16.0)
            .justify_between()
            .child(
                text(end(w.days.first()))
                    .font(k.ty.small)
                    .color(k.c.text_faint),
            )
            .child(
                text(end(w.days.last()))
                    .font(k.ty.small)
                    .color(k.c.text_faint),
            )
    };
    out.child(foot.a11y_hidden())
}

/// "Implementation 141, test gap 12, disputed 6", largest first.
pub(super) fn findings(w: &reports::Week) -> String {
    let mut all: Vec<_> = w.findings.iter().collect();
    all.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    if all.is_empty() {
        return "None".into();
    }
    let words: Vec<String> = all
        .iter()
        .enumerate()
        .map(|(i, (c, n))| {
            // A finding's cause is named by its own words, not a park's.
            let name = c.replace('_', " ");
            let name = if i == 0 { capital(&name) } else { name };
            format!("{name} {n}")
        })
        .collect();
    words.join(", ")
}

pub(in crate::ui) fn view(week: &Week, k: &Kit, device: &Device) -> El {
    let mut ranges = row().w_full().px(16.0).pt(8.0).gap(6.0).flex_wrap();
    for r in Range::ALL {
        let variant = if r == week.range {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        };
        ranges = ranges.child(
            Button::new(r.name())
                .variant(variant)
                .on_press(move |st: &mut State| choose(st, r))
                .build(k)
                .key(format!("range-{}", r.query())),
        );
    }
    let out = col().w_full().child(ranges);
    let w = match &week.read {
        Read::Loading => return out,
        Read::Failed => return out.child(failed(k)),
        Read::Ready(w) => w,
    };
    let mut said = col()
        .key("week-sentences")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(6.0);
    for s in sentences(w, week.range) {
        said = said.child(text(s).font(k.ty.ui).color(k.c.text_base).w_full().wrap());
    }
    let mut out = out.child(said);
    for p in plots(w, k) {
        out = out.child(plot(&p, w, week, k, device));
        if p.chart == Chart::Spend {
            if p.stacked {
                let mut kinds: Vec<_> = p
                    .series
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (i, s, s.values.iter().sum::<f64>()))
                    .filter(|(_, _, v)| *v > 0.0)
                    .collect();
                kinds.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
                let total: f64 = kinds.iter().map(|(_, _, v)| v).sum();
                for (_, s, value) in kinds {
                    out = out.child(
                        row()
                            .w_full()
                            .px(16.0)
                            .gap(8.0)
                            .center_y()
                            .child(el().w(10.0).h(10.0).radius(2.0).fill(s.color))
                            .child(
                                text(s.name.clone())
                                    .font(k.ty.ui)
                                    .color(k.c.text_base)
                                    .grow(1.0),
                            )
                            .child(
                                text(format!(
                                    "{} · {:.0}%",
                                    dollars(value),
                                    value / total * 100.0
                                ))
                                .font(k.ty.ui)
                                .color(k.c.text_base),
                            ),
                    );
                }
            }
            if week.repo.is_none()
                && let Some(value) = w.not_tied_usd.filter(|v| *v > 0.0)
            {
                out = out.child(
                    row()
                        .w_full()
                        .px(16.0)
                        .pt(8.0)
                        .justify_between()
                        .child(
                            text("Not tied to a repo")
                                .font(k.ty.ui)
                                .color(k.c.text_muted),
                        )
                        .child(text(dollars(value)).font(k.ty.ui).color(k.c.text_muted)),
                );
            }
        }
    }
    out.child(heading("Review findings, by cause", k)).child(
        text(findings(w))
            .key("week-findings")
            .font(k.ty.ui)
            .color(k.c.text_base)
            .px(16.0)
            .w_full()
            .wrap(),
    )
}
