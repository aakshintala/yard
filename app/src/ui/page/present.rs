//! Shared page text, failure and figure presentation.

use rune::{El, col, text};
use rune_kit::{Callout, Kit};

use crate::client::page::Format;
use crate::profile::Zone;
use crate::time::format_local;

/// Text that wraps to the width it has, so it never runs off a phone.
pub(super) fn wrapped(t: impl Into<String>) -> El {
    text(t.into()).wrap()
}

pub(super) fn weak(t: &str, k: &Kit) -> El {
    wrapped(t.to_owned()).font(k.ty.small).color(k.c.text_weak)
}

/// What a part shows in its own place when it cannot be drawn.
pub(super) fn failed(reason: &str, k: &Kit) -> El {
    Callout::danger().description(reason.to_owned()).build(k)
}

pub(super) fn unfilled(k: &Kit) -> El {
    failed("No figures: this page has not been filled", k)
}

/// `body` under a chart's label outside a panel.
pub(super) fn titled(label: &Option<String>, body: El, k: &Kit) -> El {
    let mut all = col().w_full().gap(12.0);
    if let Some(label) = label {
        all = all.child(weak(label, k));
    }
    all.child(body)
}

/// `code` as a Markdown block, fenced by more backticks than it holds in a row.
pub(super) fn fenced(code: &str, lang: Option<&str>) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let lang: String = lang
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "+-#".contains(*c))
        .collect();
    format!("{fence}{lang}\n{code}\n{fence}")
}

/// A number as its format reads: money in US dollars, percent of 100, duration in
/// milliseconds, and time in epoch milliseconds, shown in the device's zone.
pub(super) fn figure_with_money(n: f64, format: Option<Format>, zone: Zone, whole: bool) -> String {
    match format {
        Some(Format::Money) => {
            let sign = if n < 0.0 { "-" } else { "" };
            if whole && n != 0.0 && n.abs().round() == 0.0 {
                format!("{sign}<$1")
            } else {
                let amount = if whole {
                    format!("{:.0}", n.abs().round())
                } else {
                    format!("{:.2}", n.abs())
                };
                format!("{sign}${}", commas(&amount))
            }
        }
        Some(Format::Percent) => format!("{}%", plain(n)),
        Some(Format::Duration) => duration(n),
        Some(Format::Time) => format_local(zone(n as i64)),
        Some(Format::Number) | None => commas(&plain(n)),
    }
}

fn commas(s: &str) -> String {
    let (integer, fraction) = s.split_once('.').map_or((s, None), |(a, b)| (a, Some(b)));
    let (sign, digits) = integer
        .strip_prefix('-')
        .map_or(("", integer), |d| ("-", d));
    let mut out = String::from(sign);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(fraction) = fraction {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

/// `n` to two places at most.
pub(super) fn plain(n: f64) -> String {
    let s = format!("{n:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn duration(ms: f64) -> String {
    if ms.abs() < 1000.0 {
        return format!("{} ms", plain(ms));
    }
    let sign = if ms < 0.0 { "-" } else { "" };
    let s = (ms.abs() / 1000.0).round() as u64;
    match s {
        0..60 => format!("{sign}{s} s"),
        60..3600 => format!("{sign}{} min {} s", s / 60, s % 60),
        _ => format!("{sign}{} h {} min", s / 3600, s % 3600 / 60),
    }
}
