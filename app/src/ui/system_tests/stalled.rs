//! A stalled dispatcher on System and Home: the two sentences, the dot, and what wins over them.

use super::*;

/// `system` with a stall since `NOW`, at `step` when a check is running.
fn stalled(system: &str, step: Option<&str>) -> String {
    let mut value: Value = serde_json::from_str(system).unwrap();
    value["stalled"] = json!({"since": NOW, "step": step});
    value.to_string()
}

/// The status sentence and the head's word on System, served `body`.
fn shown(body: &str) -> (Vec<String>, Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/system", body);
    let rt = opened(runtime_on(&fake, kept(KEPT), WIDE, || NOW));
    (texts(&rt), fake, rt)
}

/// Whether the status sentence is led by the bad mark, whose own name is "Down".
fn bad_status_mark(rt: &Runtime<State>) -> bool {
    let [_, top, _, height] = rect(rt, "system-status");
    crate::ui_tests::on_screen(rt).iter().any(|e| {
        let [_, y, _, h] = e.rect;
        e.accessible_name.as_deref() == Some("Down") && y >= top && y + h <= top + height
    })
}

fn has_text(all: &[String], wanted: &str) -> bool {
    all.iter().any(|t| t == wanted)
}

#[test]
fn a_stall_with_no_check_running_says_yard_stopped_starting_work() {
    let (all, _, rt) = shown(&stalled(SYSTEM, None));
    assert!(bad_status_mark(&rt), "the sentence's mark");
    let says = "Yard has stopped starting work. Its last check for work finished 2 Dec 12:00.";
    assert!(has_text(&all, says), "{all:?}");
    assert!(has_text(&all, "stalled"), "{all:?}");
}

#[test]
fn a_stall_with_a_check_running_names_its_step_and_says_nothing_stopped() {
    let (all, _, rt) = shown(&stalled(SYSTEM, Some("reading main's CI")));
    assert!(bad_status_mark(&rt), "the sentence's mark");
    let says = "Yard's last full check for work finished 2 Dec 12:00. \
                The one running now is at: reading main's CI.";
    assert!(has_text(&all, says), "{all:?}");
    assert!(
        !all.iter().any(|t| t.contains("stopped starting")),
        "{all:?}"
    );
}

#[test]
fn paused_and_not_answering_win_over_a_stall() {
    let (all, ..) = shown(&stalled(PAUSED, None));
    assert!(
        all.iter().any(|t| t.starts_with("Yard is paused: ")),
        "{all:?}"
    );
    assert!(!all.iter().any(|t| t.contains("check for work")), "{all:?}");

    let (_, fake, mut rt) = shown(&stalled(SYSTEM, None));
    fake.fall_silent();
    for _ in 0..3 {
        rt.update(|st, _| super::super::system::refresh(st));
        until(&mut rt, |st| find_ref(st).is_some_and(|s| !s.busy()));
    }
    rt.frame(1.0 / 60.0);
    let all = texts(&rt);
    assert!(
        all.iter()
            .any(|t| t.starts_with("yardd is not answering since ")),
        "{all:?}"
    );
    assert!(!all.iter().any(|t| t.contains("check for work")), "{all:?}");
}

#[test]
fn a_stall_draws_the_bad_dot_and_its_word_beside_yard_and_on_the_system_row() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    nav["system"]["state"] = "stalled".into();
    fake.serve("/api/nav", nav.to_string());
    let mut rt = runtime_on(&fake, kept(KEPT), PHONE, || NOW);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    let marks = crate::ui_tests::on_screen(&rt)
        .iter()
        // The Bad mark's own name, which a screen reader is not given here.
        .filter(|e| e.role == "img" && e.accessible_name.as_deref() == Some("Down"))
        .count();
    assert_eq!(marks, 2, "the header's mark and the System row's");
    assert!(has(&rt, "bar-home-dot"));
    assert!(has_text(&texts(&rt), "stalled"), "the System row's word");
}
