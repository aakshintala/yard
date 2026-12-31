//! System's Fuel tab as console-api.md's "System" draws it: what each subscription's fuel comes
//! to at its reset, which Needs attention reads too, its runway and its row.

use rune::{El, col, el, row, text};
use rune_kit::Kit;

use super::system_page::{DAY, Mark, day_part, item, section};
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
    },
}

pub(super) fn runway(q: &Quota, _now: i64) -> Runway {
    if let (Some(at), Some(reset)) = (q.runs_out_at, q.resets_at) {
        return Runway::RunsOut {
            at,
            early: reset.saturating_sub(at).max(0) / DAY,
        };
    }
    match q.at_reset {
        Some(spare) => Runway::Lasts { spare },
        None => Runway::Unknown,
    }
}

pub(super) fn rate_words(rate: f64) -> String {
    let formatted = format!("{rate:.1}");
    format!(
        "{}% a day",
        formatted.strip_suffix(".0").unwrap_or(&formatted)
    )
}

pub(super) fn early_words(early: i64) -> String {
    if early == 0 {
        "less than a day early".into()
    } else {
        format!("{early} days early")
    }
}

/// The figure's ink; unknown projections are neutral even at zero.
pub(super) fn figure_ink(r: &Runway, left: u32, k: &Kit) -> rune::Color {
    match r {
        Runway::Unknown => k.c.text_base,
        _ if left == 0 => k.c.danger.fg,
        Runway::RunsOut { .. } if left <= 10 => k.c.danger.fg,
        Runway::RunsOut { .. } => k.c.warning.fg,
        Runway::Lasts { .. } => k.c.success.fg,
    }
}

/// The runway, `w` wide: the percent left over the empty track, in the good colour where it lasts,
/// the watch colour where it runs out and a neutral one where it cannot be told. The fill is
/// keyed `key`.
fn bar(r: &Runway, left: f32, w: f32, key: String, k: &Kit) -> El {
    let colour = if matches!(r, Runway::Unknown) {
        k.c.text_faint
    } else {
        figure_ink(r, left as u32, k)
    };
    let mut track = row().w(w).h(8.0).radius(4.0).fill(k.c.border_muted);
    let left = left.clamp(0.0, 100.0);
    if left > 0.0 {
        let filled = (w * left / 100.0).round().max(2.0);
        track = track.child(el().key(key).w(filled).h(8.0).radius(4.0).fill(colour));
    }
    track
}

/// Fuel: one stacked row per limit, `width` wide, under its service's heading and in the server's
/// order: the limit's name and reset day, then the runway, then what is left and the outcome.
pub(super) fn fuel(
    sys: &client::System,
    now: i64,
    width: f32,
    down: Option<i64>,
    at: i64,
    k: &Kit,
) -> El {
    let short = sys
        .quota
        .iter()
        .filter(|q| matches!(runway(q, now), Runway::RunsOut { .. }))
        .count();
    let mut body = col().w_full().gap(12.0);
    if sys.quota.is_empty() {
        body = body.child(text("Not known").font(k.ty.ui).color(k.c.text_muted).wrap());
    }
    let mut under = None;
    for q in &sys.quota {
        let service = q.names().map(|(service, _)| service);
        if let Some(service) = service
            && under != Some(service)
        {
            body = body.child(
                text(service.to_owned())
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .key(format!("fuel-service-{service}"))
                    .wrap(),
            );
        }
        under = service;
        let named = q.names().map_or(q.name.as_str(), |(_, limit)| limit);
        let r = runway(q, now);
        let head = row()
            .w_full()
            .gap(10.0)
            .center_y()
            .flex_wrap()
            .child(
                text(named.to_owned())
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
            text(format!("{}% left", q.left))
                .font(k.ty.small)
                .color(figure_ink(&r, q.left, k)),
        );
        if let Some(rate) = q.rate {
            foot = foot.child(
                text(rate_words(rate))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            );
        }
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
                    format!("runs out {}, {}", day_part(at), early_words(early)),
                    k,
                ))
            }
            Runway::Unknown => {}
        }
        let burn = q
            .rate
            .map(|r| format!("{r:.1}% a day over the last 24 hours"));
        let rate = q
            .rate
            .map(rate_words)
            .map_or(String::new(), |b| format!(", {b}"));
        let mut line = col()
            .key(format!("fuel-{}", q.name))
            .w_full()
            .gap(4.0)
            .label(format!("{}, {}% left{rate}", q.full_name(), q.left))
            .child(head);
        let fill = format!("fuel-{}-fill", q.name);
        line = line.child(
            bar(
                &r,
                q.left as f32,
                (width - if service.is_some() { 12.0 } else { 0.0 })
                    .max(0.0)
                    .floor(),
                fill,
                k,
            )
            .key(format!("fuel-{}-runway", q.name)),
        );
        line = line.child(foot);
        // Hover shows the burn rate, as the accessible name says it.
        if let Some(burn) = burn {
            line = line.help(burn);
        }
        body = body.child(
            col()
                .w_full()
                .pl(if service.is_some() { 12.0 } else { 0.0 })
                .child(line),
        );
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
    fn fuel_uses_service_projection_and_floors_days_early() {
        let cases = [
            (1, 1.0, DAY, 23 * DAY / 24, 0),
            (15, 20.0, DAY, 3 * DAY / 4, 0),
            (8, 20.0, 2 * DAY, 2 * DAY / 5, 1),
            (25, 20.0, 3 * DAY, 5 * DAY / 4, 1),
            (25, 20.0, 3 * DAY / 2, 5 * DAY / 4, 0),
        ];
        let mut failures = Vec::new();
        for (left, rate, reset, runs_out, early) in cases {
            let mut json: serde_json::Value = serde_json::from_str(QUOTA).unwrap();
            json["quota"] = serde_json::json!([{
                "name": "subscription", "left": left, "reset": "tomorrow",
                "rate_per_day": rate, "resets_at": NOW + reset,
                "at_reset": -1, "runs_out_at": NOW + runs_out
            }]);
            let sys = read(&json.to_string());
            let actual = runway(&sys.quota[0], NOW);
            let expected = Runway::RunsOut {
                at: NOW + runs_out,
                early,
            };
            if actual != expected {
                failures.push(format!(
                    "left={left}, rate={rate}, reset={reset}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn early_wording_distinguishes_subday_from_whole_days() {
        assert_eq!(early_words(0), "less than a day early");
        assert_eq!(early_words(1), "1 days early");
    }

    #[test]
    fn a_runway_lasts_or_runs_out_early_and_with_too_few_readings_is_unknown() {
        let mut q = read(QUOTA).quota.remove(1);
        q.rate = None;
        q.resets_at = None;
        q.at_reset = None;
        q.runs_out_at = None;
        assert_eq!(runway(&q, NOW), Runway::Unknown);
        q.rate = Some(4.0);
        q.resets_at = Some(NOW + 2 * DAY);
        q.at_reset = Some(4);
        assert_eq!(runway(&q, NOW), Runway::Lasts { spare: 4 });
        q.rate = Some(12.0);
        q.at_reset = Some(-12);
        q.runs_out_at = Some(NOW + DAY);
        let Runway::RunsOut { at, early, .. } = runway(&q, NOW) else {
            panic!()
        };
        assert_eq!((at, early), (NOW + DAY, 1));
        q.resets_at = Some(NOW + 5 * DAY);
        assert!(matches!(runway(&q, NOW), Runway::RunsOut { early: 4, .. }));
    }
}
