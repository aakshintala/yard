//! Picking among a list's equal entries by the pace of their subscriptions
//! (`docs/design/models.md`, section 3, "Equal entries"), and the rules a
//! pace does not move.

use super::*;
use crate::ports::job_runner::Pick;

/// Entries of families `a`, `b` and so on, one per mark: whether each is
/// equal to the one before it.
fn list(marks: &[bool]) -> Vec<Model> {
    ["a", "b", "c", "d"]
        .iter()
        .zip(marks)
        .map(|(family, equal)| Model {
            equal: *equal,
            ..entry(&format!("{family}-1"), family)
        })
        .collect()
}

/// A job of `kind` with each family's provider known to have room, at the
/// pace given in hundredths.
fn spec(setup: &Setup, kind: JobKind, paces: &[(&str, i64)]) -> JobSpec {
    let mut spec = setup.spec(kind);
    spec.authors.clear();
    for (family, pace) in paces {
        let provider = format!("p-{family}");
        spec.quota.known.insert(provider.clone());
        spec.quota.paces.insert(provider, *pace);
    }
    spec
}

fn taken(pick: &Pick) -> &str {
    pick.chosen.as_ref().map_or("none", |chosen| &chosen.model)
}

fn pairs<T: Clone>(rows: &[(&str, T)]) -> Vec<(String, T)> {
    rows.iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect()
}

#[test]
fn of_two_equals_the_higher_pace_is_taken_and_within_the_margin_the_first() {
    let setup = Setup::new("pace-two");
    let equals = list(&[false, true]);
    let pick = pick_from(
        &equals,
        &spec(&setup, JobKind::Build, &[("a", 93), ("b", 112)]),
    );
    assert_eq!(taken(&pick), "b-1");
    assert_eq!(pick.paces, pairs(&[("a-1", 93), ("b-1", 112)]));
    assert_eq!(
        pick.skipped,
        [(
            "a-1".to_string(),
            "its pace is 0.93: b-1, its equal, has 1.12".to_string()
        )]
    );
    // 0.1 higher is within the margin; a hundredth more is not.
    for (pace, model) in [(103, "a-1"), (104, "b-1"), (20, "a-1")] {
        let spec = spec(&setup, JobKind::Build, &[("a", 93), ("b", pace)]);
        let pick = pick_from(&equals, &spec);
        assert_eq!(taken(&pick), model, "{pace}");
        assert_eq!(pick.paces, pairs(&[("a-1", 93), ("b-1", pace)]));
    }
    // Of three, the highest, and the earlier of two alike.
    let three = list(&[false, true, true]);
    let of = |b, c| spec(&setup, JobKind::Build, &[("a", 50), ("b", b), ("c", c)]);
    assert_eq!(taken(&pick_from(&three, &of(90, 95))), "c-1");
    assert_eq!(taken(&pick_from(&three, &of(95, 95))), "b-1");
}

#[test]
fn with_no_entry_marked_the_paces_change_nothing() {
    let setup = Setup::new("pace-unmarked");
    let unmarked = list(&[false, false, false]);
    for kind in [JobKind::Build, JobKind::Fix, JobKind::Review] {
        let mut with = spec(&setup, kind, &[("a", 10), ("b", 300), ("c", 900)]);
        with.authors = vec!["a".to_string()];
        let mut without = with.clone();
        without.quota.paces.clear();
        let pick = pick_from(&unmarked, &with);
        assert_eq!(pick, pick_from(&unmarked, &without), "{kind}");
        assert!(pick.paces.is_empty());
    }
    // A mark further down the list reaches only its own group.
    let later = list(&[false, false, true]);
    let paces = [("a", 10), ("b", 100), ("c", 900)];
    let mut spec = spec(&setup, JobKind::Build, &paces);
    assert_eq!(taken(&pick_from(&later, &spec)), "a-1");
    spec.quota.out.insert("p-a".to_string(), "out".to_string());
    assert_eq!(taken(&pick_from(&later, &spec)), "c-1");
}

#[test]
fn a_review_never_moves_to_an_authors_family_for_its_pace() {
    let setup = Setup::new("pace-review");
    let paces = [("a", 50), ("b", 300), ("c", 90)];
    let equals = list(&[false, true, true]);
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        let mut spec = spec(&setup, kind, &paces);
        spec.authors = vec!["b".to_string()];
        let pick = pick_from(&equals, &spec);
        assert_eq!(taken(&pick), "c-1", "{kind}");
        assert_eq!(pick.paces, pairs(&[("a-1", 50), ("c-1", 90)]));
        // As a preference it still comes before pace.
        spec.family_preference = Some(Box::default());
        assert_eq!(taken(&pick_from(&equals, &spec)), "c-1", "{kind}");
    }
    // A plan verify's fallback on the planner's family stays the last resort.
    let equals = list(&[false, true]);
    let mut spec = spec(&setup, JobKind::PlanVerify, &paces);
    spec.authors = vec!["b".to_string()];
    assert_eq!(taken(&pick_from(&equals, &spec)), "a-1");
    spec.quota.out.insert("p-a".to_string(), "out".to_string());
    assert_eq!(taken(&pick_from(&equals, &spec)), "b-1");
}

#[test]
fn a_fix_stays_on_its_builds_family_whatever_the_paces() {
    let setup = Setup::new("pace-fix");
    let mut spec = spec(&setup, JobKind::Fix, &[("a", 50), ("b", 300)]);
    spec.builder = Some("a".to_string());
    assert_eq!(taken(&pick_from(&list(&[false, true]), &spec)), "a-1");
}

#[test]
fn an_entry_held_under_its_floor_is_not_taken_for_its_pace() {
    let setup = Setup::new("pace-floor");
    let mut spec = spec(&setup, JobKind::Build, &[("a", 50), ("b", 300)]);
    let why = "p-b under its min_left".to_string();
    spec.quota.held.insert("p-b".to_string(), why);
    let pick = pick_from(&list(&[false, true]), &spec);
    assert_eq!(taken(&pick), "a-1");
    assert!(pick.paces.is_empty(), "one entry is no comparison");
}

#[test]
fn a_harness_the_host_refuses_is_not_taken_and_does_not_join_two_groups() {
    let setup = Setup::new("pace-host");
    let refusing = |list: &[Model], spec: &JobSpec, model: &str| {
        pick_refused(list, spec, |entry| {
            (entry.model == model).then(|| "codex".to_string())
        })
    };
    let paces = [("a", 50), ("b", 300), ("c", 90)];
    let spec = spec(&setup, JobKind::Build, &paces);
    let equals = list(&[false, true, true]);
    assert_eq!(taken(&refusing(&equals, &spec, "b-1")), "c-1");
    // `b` and `c` are equals, `a` is not theirs: with `b` refused, `c` is
    // no equal of `a`.
    let groups = list(&[false, false, true]);
    assert_eq!(taken(&refusing(&groups, &spec, "b-1")), "a-1");
}

#[test]
fn a_pin_the_same_retry_and_a_running_session_keep_their_entry() {
    let setup = Setup::new("pace-pin");
    let mut config = setup.config();
    let equals = list(&[false, true]);
    config
        .models
        .insert((JobKind::Build, Tier::Normal), equals.clone());
    let runner = LiveJobRunner::new(config);
    let paces = [("a", 50), ("b", 300)];
    let free = spec(&setup, JobKind::Build, &paces);
    assert_eq!(taken(&runner.pick(&free).unwrap()), "b-1");
    let mut pinned = free.clone();
    pinned.quota.pin = Some(Box::new(crate::store::ModelPin {
        model: "a-1".to_string(),
        by: "surveyor".to_string(),
    }));
    assert_eq!(taken(&runner.pick(&pinned).unwrap()), "a-1");

    let mut retry = free.clone();
    retry.quota.same = Some("a-1".to_string());
    assert_eq!(taken(&pick_from(&equals, &retry)), "a-1");
    let mut session = free;
    session.lane.session_model = Some("a-1".to_string());
    assert_eq!(taken(&pick_from(&equals, &session)), "a-1");
}

#[test]
fn an_unknown_equal_comes_after_the_known_and_one_with_no_pace_is_not_compared() {
    let setup = Setup::new("pace-unknown");
    let equals = list(&[false, true, true]);
    // `a` has no reading: `b` and `c` are compared.
    let known = spec(&setup, JobKind::Build, &[("b", 50), ("c", 90)]);
    let pick = pick_from(&equals, &known);
    assert_eq!(taken(&pick), "c-1");
    assert_eq!(pick.paces, pairs(&[("b-1", 50), ("c-1", 90)]));
    assert_eq!(
        pick.skipped[0].1,
        "no reading of p-a: tried after an entry known to have room"
    );
    // A first entry with room and no pace is kept.
    let mut spec = spec(&setup, JobKind::Build, &[("b", 50), ("c", 90)]);
    spec.quota.known.insert("p-a".to_string());
    let pick = pick_from(&equals, &spec);
    assert_eq!((taken(&pick), pick.paces.len()), ("a-1", 0));
    // A later one is passed over, and says so.
    spec.quota.paces.insert("p-a".to_string(), 20);
    spec.quota.paces.remove("p-b");
    let pick = pick_from(&equals, &spec);
    assert_eq!(taken(&pick), "c-1");
    assert_eq!(
        pick.skipped[1],
        (
            "b-1".to_string(),
            "no pace to compare with c-1, its equal".to_string()
        )
    );
}
