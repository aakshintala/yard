//! Findings 108–111: service projections, not display-rounded rates, drive all three views.

use super::*;

fn projection(left: i64, rate: f64, reset: i64, runs_out: i64) -> String {
    edited(QUIET, |v| {
        v["quota"] = json!([{
            "name": "subscription", "left": left, "reset": "tomorrow",
            "rate_per_day": rate, "resets_at": NOW + reset,
            "at_reset": -1, "runs_out_at": NOW + runs_out
        }]);
    })
}

#[test]
fn finding_108_fuel_warns_and_counts_the_service_projected_shortage() {
    let (_, mut rt) = system(&projection(1, 1.0, DAY, 23 * DAY / 24), PHONE);
    tab(&mut rt, "fuel");
    let words = texts(&rt);
    assert!(
        words
            .iter()
            .any(|s| s == "1 of 1 run out before their reset"),
        "{words:?}"
    );
    assert!(!words.iter().any(|s| s.starts_with("lasts,")), "{words:?}");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("fuel-subscription-fill")
        .expect("the warning fill renders")
        .to_rgba()
        .unwrap();
    let middle = (8 * w + w / 2) as usize * 4;
    let colour = crate::ui::theme::kit(false).c.warning.fg;
    let srgb = |c: f32| {
        if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    };
    let expected = [colour.r, colour.g, colour.b].map(|c| (srgb(c) * 255.0).round() as u8);
    assert!(
        rgba[middle..middle + 3]
            .iter()
            .zip(expected)
            .all(|(drawn, want)| drawn.abs_diff(want) <= 1)
    );
}

#[test]
fn finding_109_fuel_floors_whole_days_and_names_a_subday_gap() {
    for (left, reset, runs_out, expected) in [
        (15, DAY, 3 * DAY / 4, "less than a day early"),
        (8, 2 * DAY, 2 * DAY / 5, "1 days early"),
    ] {
        let (_, mut rt) = system(&projection(left, 20.0, reset, runs_out), PHONE);
        tab(&mut rt, "fuel");
        let words = texts(&rt);
        assert!(words.iter().any(|s| s.contains(expected)), "{words:?}");
    }
}

#[test]
fn finding_110_attention_and_fuel_agree_on_floored_days() {
    for (reset, attention, fuel) in [
        (3 * DAY, "1 days before it resets", "1 days early"),
        (
            3 * DAY / 2,
            "less than a day before it resets",
            "less than a day early",
        ),
    ] {
        let (_, mut rt) = system(&projection(25, 20.0, reset, 5 * DAY / 4), PHONE);
        let words = texts(&rt);
        assert!(words.iter().any(|s| s.contains(attention)), "{words:?}");
        tab(&mut rt, "fuel");
        let words = texts(&rt);
        assert!(words.iter().any(|s| s.contains(fuel)), "{words:?}");
    }
}

#[test]
fn finding_111_overview_does_not_recompute_from_the_rounded_rate() {
    let (_, rt) = system(&projection(1, 1.0, DAY, 23 * DAY / 24), PHONE);
    let words = texts(&rt);
    assert!(
        words
            .iter()
            .any(|s| s == "1 of 1 runs out before its reset"),
        "{words:?}"
    );
    assert!(
        !words.iter().any(|s| s == "Lasts until it resets"),
        "{words:?}"
    );
}
