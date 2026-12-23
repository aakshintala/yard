//! System's Fuel tab as console-api.md's "System" draws it: what each subscription's fuel comes
//! to at its reset, which Needs attention reads too, its runway and its row.

use rune::{El, col, el, row, text};
use rune_kit::Kit;

use super::system_page::{DAY, Mark, day_part, item, mark, section};
use crate::client::system::{self as client, Quota};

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

/// The runway, `w` wide: a bar from now to the reset, good to the end where it lasts; where it
/// runs out, the watch colour to that moment, hatched to the end, the watch mark at the break.
fn bar(r: &Runway, first: bool, w: f32, k: &Kit) -> El {
    let mut track = row().w(w).h(8.0).radius(4.0).fill(k.c.bg_deep);
    match r {
        Runway::Lasts { .. } => {
            track = track.child(el().w(w).h(8.0).radius(4.0).fill(k.c.success.fg))
        }
        Runway::RunsOut { share, .. } => {
            let filled = (w * share.clamp(0.0, 1.0)).round();
            let mut hatch = row().w(w - filled).h(8.0).gap(3.0);
            for _ in 0..((w - filled) / 5.0) as usize {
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
                .w(w)
                .child(el().w((w * share.clamp(0.0, 1.0) - 7.0).max(0.0)))
                .child(mark(Mark::Watch, k)),
        );
    }
    if first {
        out = out.child(
            row()
                .w(w)
                .child(text("now").font(k.ty.small).color(k.c.text_faint).grow(1.0))
                .child(text("reset").font(k.ty.small).color(k.c.text_faint)),
        );
    }
    out
}

/// Fuel: one stacked row per subscription, `width` wide, least left at reset first: its name and
/// reset day, then the runway, then what is left and the outcome.
pub(super) fn fuel(
    sys: &client::System,
    now: i64,
    width: f32,
    down: Option<i64>,
    at: i64,
    k: &Kit,
) -> El {
    let mut quota: Vec<&Quota> = sys.quota.iter().collect();
    quota.sort_by(|a, b| at_reset(a, now).total_cmp(&at_reset(b, now)));
    let short = quota
        .iter()
        .filter(|q| matches!(runway(q, now), Runway::RunsOut { .. }))
        .count();
    let mut body = col().w_full().gap(12.0);
    if quota.is_empty() {
        body = body.child(text("Not known").font(k.ty.ui).color(k.c.text_muted).wrap());
    }
    let mut first = true;
    for q in quota {
        let r = runway(q, now);
        let head = row()
            .w_full()
            .gap(10.0)
            .center_y()
            .flex_wrap()
            .child(
                text(q.name.clone())
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .wrap(),
            )
            .child(
                text(q.reset.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            );
        let mut foot = row().w_full().gap(10.0).center_y().flex_wrap().child(
            text(format!("{}% left", q.left)).font(k.ty.small).color(
                if matches!(r, Runway::RunsOut { .. }) {
                    k.c.warning.fg
                } else {
                    k.c.text_base
                },
            ),
        );
        match r {
            Runway::Lasts { spare } => {
                foot = foot.child(
                    text(format!("lasts, {spare}% to spare"))
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
            }
            Runway::RunsOut { at, early, .. } => {
                foot = foot.child(item(
                    Mark::Watch,
                    format!("runs out {}, {early} days early", day_part(at)),
                    k,
                ))
            }
            Runway::Unknown => {}
        }
        let burn = q
            .rate
            .map(|r| format!("{r:.1}% a day over the last 24 hours"));
        let rate = burn.as_ref().map_or(String::new(), |b| format!(", {b}"));
        let mut line = col()
            .key(format!("fuel-{}", q.name))
            .w_full()
            .gap(4.0)
            .label(format!("{}, {}% left{rate}", q.name, q.left))
            .child(head);
        if r != Runway::Unknown {
            line =
                line.child(bar(&r, first, width.floor(), k).key(format!("fuel-{}-runway", q.name)));
            first = false;
        }
        line = line.child(foot);
        // Hover shows the burn rate, as the accessible name says it.
        if let Some(burn) = burn {
            line = line.help(burn);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::system::QUOTA;

    const NOW: i64 = 1_796_212_800_000;

    fn read(json: &str) -> client::System {
        serde_json::from_str(json).unwrap()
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
}
