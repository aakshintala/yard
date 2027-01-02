//! The role names list (roles.md section 6, part 1a) through the real
//! activation start: a session start, the improve run and the status note
//! each carry the list in the brief the job is started with (t-1586).

use super::*;
use crate::brief::FIXED_CLOSE;

/// Name the role itself "Lantern" and the other roles, so the list has
/// more than one line and the reader's own is among them.
fn name_the_role(h: &Harness) {
    let roles = h.config.role_names();
    h.store.set_role_name(ROLE, "Lantern", &roles).unwrap();
}

/// The brief the job was started with for activation `id`.
fn brief_of_activation(h: &Harness, id: i64) -> String {
    h.jobs
        .started()
        .into_iter()
        .find(|spec| spec.activation.as_ref().map(|a| a.id) == Some(id))
        .unwrap_or_else(|| panic!("activation {id} was not started"))
        .brief
}

/// The text of a brief up to and including its fixed part.
fn fixed(brief: &str) -> &str {
    let end = brief.find(FIXED_CLOSE).expect("a fixed part") + FIXED_CLOSE.len();
    &brief[..end]
}

#[test]
fn role_briefs_show_current_access_without_guessing() {
    let mut h = harness("");
    let repo = h.config.repos.keys().next().unwrap().clone();
    let other = "example/changed".to_string();
    let mut settings = h.config.repos.remove(&repo).unwrap();
    settings.role = None;
    settings.import.triage = None;
    settings.second_review = None;
    h.config.repos.clear();
    h.config.repos.insert(repo.clone(), settings.clone());
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let text = h.fresh(id).text();
    assert!(text.contains("Preflight: authenticated gh repos: none; workflows: not granted; table discovery: `yard query --schema`."), "{text}");

    settings.role = Some(ROLE.into());
    h.config.repos.insert(repo.clone(), settings.clone());
    let text = h.fresh(id).text();
    assert!(
        text.contains(&format!(
            "Preflight: authenticated gh repos: {repo}; workflows: not granted;"
        )),
        "{text}"
    );
    let subject = h.row(id).subject;
    let preview = super::standup::yard(
        &h,
        &["activation", "brief", "--role", ROLE, "--subject", &subject],
    );
    assert!(preview.text.contains(&format!("Preflight: authenticated gh repos: {repo}; workflows: not granted; table discovery: `yard query --schema`.")), "{}", preview.text);

    h.config.repos.clear();
    h.config.repos.insert(other.clone(), settings);
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .may
        .push(crate::config::Grant::Workflows);
    let text = h.fresh(id).text();
    assert!(
        text.contains(&format!(
            "Preflight: authenticated gh repos: {other}; workflows: granted;"
        )),
        "{text}"
    );
    assert!(
        !text.contains(&format!("authenticated gh repos: {repo};")),
        "{text}"
    );

    let mut mapped = h.config.repos.remove(&other).unwrap();
    mapped.role = None;
    mapped.import.triage = Some(ROLE.into());
    let mut unrelated = mapped.clone();
    unrelated.import.triage = None;
    h.config.repos.insert(other.clone(), mapped.clone());
    h.config
        .repos
        .insert("example/unrelated".into(), unrelated.clone());
    let text = h.fresh(id).text();
    assert!(
        text.contains("authenticated gh repos: example/changed; workflows: granted;"),
        "triage: {text}"
    );

    mapped.import.triage = None;
    mapped.second_review = Some(crate::config::SecondReview {
        role: ROLE.into(),
        paths: vec![],
        check_paths: vec![],
    });
    h.config.repos.insert(other.clone(), mapped);
    let text = h.fresh(id).text();
    assert!(
        text.contains("authenticated gh repos: example/changed; workflows: granted;"),
        "second review: {text}"
    );

    h.config.repos.insert(other, unrelated);
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .chief = true;
    let text = h.fresh(id).text();
    assert!(
        text.contains(
            "authenticated gh repos: example/changed, example/unrelated; workflows: granted;"
        ),
        "chief: {text}"
    );
}

#[test]
fn a_session_start_brief_carries_the_list_in_its_fixed_part() {
    let h = harness("");
    name_the_role(&h);
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let ids = h.tick();
    let session = ids
        .into_iter()
        .find(|id| {
            let subject = h.row(*id).subject;
            !subject.starts_with("status:") && subject != "improve"
        })
        .expect("a session activation");
    let fixed = fixed(&brief_of_activation(&h, session)).to_string();
    assert!(fixed.contains("## Role names\n"), "{fixed}");
    assert!(fixed.contains("- flywheel: Lantern\n"), "{fixed}");
}

#[test]
fn an_improve_run_brief_carries_the_list_in_its_fixed_part() {
    let h = harness("");
    name_the_role(&h);
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert_eq!(h.tick().len(), 1);
    h.tick();
    h.jobs.hold(true);
    h.clock.advance(DAY);
    let [run] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).subject, "improve");
    let fixed = fixed(&brief_of_activation(&h, run)).to_string();
    assert!(fixed.contains("## Role names\n"), "{fixed}");
    assert!(fixed.contains("- flywheel: Lantern\n"), "{fixed}");
}

#[test]
fn a_status_note_brief_carries_the_list_after_its_preamble() {
    let mut h = harness("");
    name_the_role(&h);
    h.config.status.every_hours = 4;
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let ids = h.tick();
    let note = ids
        .into_iter()
        .find(|id| h.row(*id).subject.starts_with("status:"))
        .expect("a status activation");
    let brief = brief_of_activation(&h, note);
    let preamble_end = brief
        .find("writing its status note")
        .expect("the status preamble");
    let list = brief.find("## Role names\n").expect("the role names list");
    assert!(list > preamble_end, "{brief}");
    assert!(brief.contains("- flywheel: Lantern\n"), "{brief}");
}
