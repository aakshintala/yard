//! The shared sweep: reminders and alerts of one boundary in bounded, frozen
//! parts (roles.md section 3, "The shared sweep").

use super::*;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::{Commitment, CommitmentState, Declare, NewReach};

const MINUTE: Duration = Duration::from_secs(60);
const QUARTER: i64 = 15 * 60_000;
pub(super) const NORMAL: &str = "model-a";
pub(super) const CHEAP: &str = "model-b-cheap";

/// The role with `role` in its table and a shared sweep of 15 minutes and
/// `members` members a run.
pub(super) fn shared(role: &str, members: usize) -> Harness {
    let mut h = harness(role);
    sweep(&mut h, 15, members);
    h
}

pub(super) fn sweep(h: &mut Harness, minutes: u32, members: usize) {
    h.config.sweep.minutes = minutes.into();
    h.config.sweep.max_members = members;
    // Patient members have their own tests, in `patient_sweeps.rs`.
    h.config.sweep.patient_minutes = 0;
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare);
    h.store = store.with_routing(h.config.park_routing());
}

pub(super) fn entry(key: &str, model: &str) -> String {
    format!(
        "wake_models.{key} = {{ model = \"{model}\", effort = \"low\", family = \"family-a\" }}\n"
    )
}

fn one_cheap() -> String {
    entry("reminder", CHEAP) + &entry("alert", CHEAP)
}

pub(super) fn remind(h: &Harness, text: &str) -> Commitment {
    h.store.add_commitment(ROLE, "in:2m", text, 30).unwrap()
}

pub(super) fn alert(h: &Harness, name: &str) -> (TicketId, i64) {
    let t = ticket(&h.store, name, &[]).id;
    let new = NewPost {
        sender: "yardd".into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Alert,
        ticket: Some(t),
        reply_to: None,
        body: format!("{t} stalled: {name}"),
    };
    (t, h.store.new_post(&new).unwrap().id)
}

/// Let `minutes` pass, fire what is due and tick once.
pub(super) fn later(h: &Harness, minutes: u32) -> Vec<i64> {
    h.clock.advance(minutes * MINUTE);
    h.store.fire_due().unwrap();
    h.tick()
}

/// Fire what is due, with no tick between, then tick at the next boundary.
pub(super) fn boundary(h: &Harness) -> Vec<i64> {
    h.clock.advance(3 * MINUTE);
    h.store.fire_due().unwrap();
    let wait = QUARTER - h.store.now().0.rem_euclid(QUARTER);
    h.clock.advance(Duration::from_millis(wait as u64));
    h.tick()
}

/// The subject of the brief of the `n`th job started.
pub(super) fn brief(h: &Harness, n: usize) -> String {
    section(&h.jobs.started()[n].brief, "Subject").to_string()
}

fn done(h: &Harness, one: &Commitment) {
    h.store
        .close_commitment(one.id, CommitmentState::Done, None)
        .unwrap();
}

pub(super) fn batch(h: &Harness, id: i64) -> i64 {
    h.row(id).subject().unwrap().id.unwrap()
}

pub(super) fn end(h: &Harness, id: i64, succeeded: bool) {
    let exit = Exit::Job { succeeded };
    h.store.end_activation(id, exit, &Ended::default()).unwrap();
}

pub(super) fn model(h: &Harness, id: i64) -> String {
    h.row(id).model.unwrap()
}

#[test]
fn swept_thread_reply_uses_topic_model() {
    let settings = entry("topic", "model-b-topic") + &entry("post", "model-b-post");
    let h = shared(&settings, 10);
    let root = h.post(ROLE, "surveyor", PostKind::Post, None);
    h.post("surveyor", ROLE, PostKind::Post, Some(root));
    let [id] = boundary(&h).try_into().unwrap();
    assert!(
        model(&h, id).starts_with("model-b-topic"),
        "{}",
        model(&h, id)
    );
}

#[test]
fn swept_root_and_reply_use_topic_without_a_post_entry() {
    for reply in [false, true] {
        let h = shared(&entry("topic", "model-b-topic"), 10);
        if reply {
            let root = h.post(ROLE, "surveyor", PostKind::Post, None);
            h.post("surveyor", ROLE, PostKind::Post, Some(root));
        } else {
            h.post("surveyor", ROLE, PostKind::Post, None);
        }
        let [id] = boundary(&h).try_into().unwrap();
        assert!(
            model(&h, id).starts_with("model-b-topic"),
            "reply={reply}: {}",
            model(&h, id)
        );
    }
}

#[test]
fn swept_root_uses_topic_not_a_different_post_model() {
    let settings = entry("topic", "model-b-topic") + &entry("post", "model-b-post");
    let h = shared(&settings, 10);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = boundary(&h).try_into().unwrap();
    assert!(
        model(&h, id).starts_with("model-b-topic"),
        "{}",
        model(&h, id)
    );
}

#[test]
fn reminders_events_alerts_stops_and_role_posts_of_one_boundary_share_a_run() {
    let mut h = shared("wake_on = [\"post:post\"]\n", 10);
    let about = ticket(&h.store, "landed", &[]).id;
    let timed = remind(&h, "water");
    let event = h
        .store
        .add_commitment(ROLE, &format!("ticket:{about}:closed"), "follow up", 30)
        .unwrap();
    let every_new = h
        .store
        .add_repeating_commitment(ROLE, "ticket:*:new", "read it", 30, Some(1_000_000))
        .unwrap();
    h.store.close_ticket(about).unwrap();
    let (_, post) = alert(&h, "stall");
    let stopped = ticket(&h.store, "stopped", &[]).id;
    h.park(stopped);
    let ask = h.post("surveyor", ROLE, PostKind::Post, None);
    let role_alert = h.post("surveyor", ROLE, PostKind::Alert, None);
    // The old sweeps' 10-minute boundary starts nothing.
    assert!(later(&h, 11).is_empty());
    let [id] = later(&h, 4).try_into().unwrap();
    assert!(h.row(id).subject.starts_with("due:S-"));
    assert_eq!(h.row(id).wake_reason.as_deref(), Some("sweep"));
    let brief = brief(&h, 0);
    for name in [
        timed.name(),
        event.name(),
        every_new.name(),
        format!("P-{post}"),
        format!("Stopped ticket {stopped} "),
        format!("P-{ask}"),
        format!("P-{role_alert}"),
    ] {
        assert!(brief.contains(&name), "{name}: {brief}");
    }
    assert_eq!(h.rows().len(), 1);
    h.writing(Some(id));
    for forbidden in [post, role_alert] {
        let error = h
            .store
            .pass_post(forbidden, "not a role post")
            .unwrap_err()
            .to_string();
        assert!(!error.is_empty());
    }
}

#[test]
fn zero_keeps_the_two_sweeps_and_starts_an_event_reminder_at_once() {
    let h = harness("");
    let about = ticket(&h.store, "landed", &[]).id;
    let event = h
        .store
        .add_commitment(ROLE, &format!("ticket:{about}:closed"), "follow up", 30)
        .unwrap();
    h.store.close_ticket(about).unwrap();
    let [own] = h.tick().try_into().unwrap();
    assert_eq!(h.row(own).subject, format!("due:{}", event.id));
    done(&h, &event);
    h.tick();
    remind(&h, "water");
    alert(&h, "stall");
    later(&h, 3);
    later(&h, 7);
    h.tick();
    let subjects: Vec<String> = h.rows().into_iter().map(|row| row.subject).collect();
    assert!(subjects.iter().any(|one| one.starts_with("due:R-")));
    assert!(subjects.iter().any(|one| one.starts_with("alerts")));
    assert!(!subjects.iter().any(|one| one.starts_with("due:S-")));
}

#[test]
fn a_part_is_frozen_and_drops_what_closed_before_its_launch() {
    let h = shared("max_parallel = 1\n", 10);
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [busy] = h.tick().try_into().unwrap();
    let (kept, closed) = (remind(&h, "water"), remind(&h, "feed"));
    let (gone, lifted) = alert(&h, "stall");
    assert!(boundary(&h).is_empty());
    // Queued behind the owner's post: its members only leave.
    let (_, new) = alert(&h, "later");
    done(&h, &closed);
    h.store.close_ticket(gone).unwrap();
    assert!(later(&h, 1).is_empty());
    end(&h, busy, true);
    h.tick();
    let part = h
        .rows()
        .into_iter()
        .find(|row| row.subject.starts_with("due:S-") && row.model.is_some())
        .unwrap();
    let brief = brief(&h, h.jobs.started().len() - 1);
    assert!(brief.contains(&kept.name()), "{brief}");
    for gone in [
        closed.name(),
        format!("P-{lifted}:"),
        format!("P-{new}"),
        format!("P-{lifted} "),
    ] {
        assert!(!brief.contains(&gone), "{gone}: {brief}");
    }
    let cost = h.store.sweep_cost(batch(&h, part.id)).unwrap().unwrap();
    assert_eq!(cost.members, 1);
}

#[test]
fn a_part_with_nothing_still_open_starts_no_session() {
    let h = shared("max_parallel = 1\n", 10);
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [busy] = h.tick().try_into().unwrap();
    let only = remind(&h, "water");
    let ask = h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(boundary(&h).is_empty());
    h.post(ROLE, "surveyor", PostKind::Post, Some(ask));
    done(&h, &only);
    end(&h, busy, true);
    h.tick();
    h.tick();
    assert_eq!(
        h.jobs
            .started()
            .iter()
            .filter(|job| job.brief.contains("water"))
            .count(),
        0
    );
    assert!(
        h.rows()
            .iter()
            .filter(|row| row.subject.starts_with("due:S-"))
            .all(|row| row.model.is_none() && row.state == ActivationState::Ended)
    );
}

#[test]
fn members_over_the_limit_take_a_second_run_of_the_same_boundary() {
    let h = shared("", 2);
    let all = ["one", "two", "three"].map(|text| remind(&h, text));
    let mut started = boundary(&h);
    started.extend(h.tick());
    assert_eq!(started.len(), 2);
    assert!(brief(&h, 0).contains(&all[0].name()) && brief(&h, 0).contains(&all[1].name()));
    assert!(!brief(&h, 0).contains(&all[2].name()));
    assert!(brief(&h, 1).contains(&all[2].name()));
    assert_eq!(members(&h, &started), [2, 1]);
}

/// How many members the run of each of `runs` started with.
fn members(h: &Harness, runs: &[i64]) -> Vec<i64> {
    runs.iter()
        .map(|id| h.store.sweep_cost(batch(h, *id)).unwrap().unwrap().members)
        .collect()
}

#[test]
fn members_over_the_subject_size_take_a_second_run_of_the_same_boundary() {
    let h = shared("subject_max_bytes = 512\n", 10);
    let all = ["a", "b", "c"].map(|text| remind(&h, &text.repeat(300)));
    let mut started = boundary(&h);
    // No later boundary comes: the clock stands still.
    for _ in 0..4 {
        started.extend(h.tick());
    }
    assert_eq!(members(&h, &started), [1, 1, 1]);
    for (n, one) in all.iter().enumerate() {
        let brief = brief(&h, n);
        assert!(brief.contains(&one.text), "{brief}");
        assert!(!brief.contains("left out"), "{brief}");
    }
}

#[test]
fn the_owners_and_urgent_work_starts_at_once() {
    let h = shared("", 10);
    let started = |h: &Harness| h.tick().len();
    h.post("owner", ROLE, PostKind::Post, None);
    assert_eq!(started(&h), 1);
    h.tick();
    let ask = h.post(ROLE, "owner", PostKind::Question, None);
    h.post("owner", ROLE, PostKind::Answer, Some(ask));
    assert_eq!(started(&h), 1);
    h.tick();
    h.post("owner", ROLE, PostKind::Decision, None);
    assert_eq!(started(&h), 1);
    h.tick();
    h.post("surveyor", ROLE, PostKind::Decision, None);
    assert_eq!(started(&h), 1);
    h.tick();

    let deadline = h
        .store
        .add_commitment_on_time(ROLE, "in:2m", "the deadline", 30, false)
        .unwrap();
    assert_eq!(later(&h, 3).len(), 1);
    done(&h, &deadline);
    h.tick();

    let t = ticket(&h.store, "one", &[]).id;
    h.store
        .second_review_alert(&crate::store::second_review::SecondReviewAsk {
            ticket: t,
            title: "one",
            pr: None,
            head: "abc123",
            paths: &[],
            check: &[".github/workflows/ci.yml".to_string()],
            role: ROLE,
        })
        .unwrap()
        .unwrap();
    assert_eq!(started(&h), 1);
    assert!(!h.rows().iter().any(|row| row.subject.starts_with("due:S-")));
}

/// Red main and a failed release start their role's run on the next tick.
#[test]
fn a_red_main_and_a_failed_release_start_at_once() {
    for name in ["main:example/widgets", "release:example/widgets"] {
        let h = shared("", 10);
        let t = ticket(&h.store, "held", &[]).id;
        h.store.condition_hold(name, t).unwrap();
        h.store
            .condition_alert(name, 0, Some("Failed: ci."))
            .unwrap();
        let [id] = h.tick().try_into().unwrap();
        assert!(!h.row(id).subject.starts_with("due:S-"), "{name}");
    }
}

#[test]
fn a_failed_run_returns_every_member_and_a_second_clean_one_ends_the_returns() {
    let h = shared("", 10);
    let one = remind(&h, "water");
    let (_, post) = alert(&h, "stall");
    let ask = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let mut runs = boundary(&h);
    h.tick();
    for _ in 0..5 {
        runs.extend(later(&h, 15));
        h.tick();
    }
    // The failed one, then two clean ones that leave both open.
    assert_eq!(runs.len(), 3, "{:?}", h.rows());
    for n in 0..3 {
        let brief = brief(&h, n);
        assert!(brief.contains(&one.name()), "{n}: {brief}");
        assert!(brief.contains(&format!("P-{post}")), "{n}: {brief}");
        assert!(brief.contains(&format!("P-{ask}")), "{n}: {brief}");
    }
}

#[test]
fn a_sweep_can_pass_a_role_post_without_ending_the_run() {
    for answer in [false, true] {
        let mut h = shared("", 10);
        h.jobs.hold(true);
        let post = h.post("surveyor", ROLE, PostKind::Post, None);
        let other = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = boundary(&h).try_into().unwrap();
        h.writing(Some(id));
        assert!(h.store.pass_post(999999, "not a member").is_err());
        h.store.pass_post(post, "nothing to add").unwrap();
        assert!(h.row(id).declared.is_none());
        let refusal = h
            .store
            .declare_activation_end(id, &Declare::Settled, "looked")
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(&format!("P-{other}")), "{refusal}");
        assert!(!refusal.contains(&format!("P-{post},")), "{refusal}");
        if answer {
            h.post(ROLE, "surveyor", PostKind::Post, Some(other));
            h.store
                .declare_activation_end(id, &Declare::Settled, "looked")
                .unwrap();
        }
        h.writing(None);
        end(&h, id, true);
        let next = later(&h, 15);
        if answer {
            assert!(next.is_empty());
        } else {
            let [next] = next.try_into().unwrap();
            let names: Vec<_> = h
                .store
                .current_sweep_items(batch(&h, next))
                .unwrap()
                .iter()
                .map(|item| item.name())
                .collect();
            assert_eq!(names, [format!("P-{other}")]);
        }
    }
}

#[test]
fn passing_a_shared_post_does_not_handle_another_roles_wait() {
    let mut h = shared(
        "max_tokens_per_day = 100000000\n\n[roles.other]\ncharter = {CHARTER}\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\nmax_tokens_per_day = 100000000\n",
        10,
    );
    h.jobs.hold(true);
    let new = NewPost {
        sender: "surveyor".into(),
        addressee: Some("all".into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Please look".into(),
    };
    let post = h
        .store
        .new_post_with(&new, &[ROLE.into(), "other".into()], (None, None), None)
        .unwrap()
        .id;
    let runs = boundary(&h);
    let ours = *runs.iter().find(|id| h.row(**id).role == ROLE).unwrap();
    let theirs = *runs.iter().find(|id| h.row(**id).role == "other").unwrap();
    h.writing(Some(ours));
    h.store.pass_post(post, "nothing to add").unwrap();
    let names: Vec<_> = h
        .store
        .current_sweep_items(batch(&h, theirs))
        .unwrap()
        .iter()
        .map(|item| item.name())
        .collect();
    assert_eq!(names, [format!("P-{post}")]);
}

#[test]
fn turning_the_sweep_off_starts_the_matches_still_waiting() {
    for kind in [PostKind::Post, PostKind::Alert] {
        let mut h = shared("", 10);
        h.store
            .add_repeating_commitment(ROLE, "ticket:*:new", "read it", 30, Some(1_000_000))
            .unwrap();
        ticket(&h.store, "one", &[]);
        let post = h.post("surveyor", ROLE, kind, None);
        assert!(h.tick().is_empty());
        sweep(&mut h, 0, 10);
        let started = h.tick();
        assert_eq!(started.len(), 2);
        assert!(
            started
                .iter()
                .any(|id| h.row(*id).subject == format!("post:{post}"))
        );
        assert!(
            h.jobs
                .started()
                .iter()
                .any(|job| job.brief.contains(&format!("P-{post}")))
        );
        h.tick();
        assert!(later(&h, 15).is_empty());
    }
}

#[test]
fn a_follow_up_after_settlement_waits_but_a_later_settlement_clears_it() {
    for settle_after in [false, true] {
        let h = shared("", 10);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        if !settle_after {
            h.store.resolve_topic(root, "yardd", None).unwrap();
        }
        let follow_up = h.post("surveyor", ROLE, PostKind::Post, Some(root));
        if settle_after {
            h.store.resolve_topic(root, "yardd", None).unwrap();
        }
        // Inspect the frozen sweep through its public members.
        h.clock.advance(15 * MINUTE);
        h.store.sweep_roles().unwrap();
        let parts: Vec<_> = h
            .rows()
            .into_iter()
            .filter(|row| row.subject.starts_with("due:S-"))
            .collect();
        assert_eq!(parts.len(), usize::from(!settle_after));
        if let Some(part) = parts.first() {
            let items = h
                .store
                .current_sweep_items(part.subject().unwrap().id.unwrap())
                .unwrap();
            assert_eq!(
                items.iter().map(|item| item.name()).collect::<Vec<_>>(),
                [format!("P-{follow_up}")]
            );
        }
    }
}

#[test]
fn a_post_in_a_major_decision_thread_leaves_the_cheap_part() {
    let h = shared(&entry("post", CHEAP), 10);
    let decision = NewPost {
        sender: "surveyor".into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Decision,
        ticket: None,
        reply_to: None,
        body: "A ruling\nRead at: none.\nRule.".into(),
    };
    let root = h
        .store
        .new_post_with(
            &decision,
            &[ROLE.into()],
            (None, None),
            Some(&NewReach {
                major: true,
                ..NewReach::default()
            }),
        )
        .unwrap()
        .id;
    let hard = h.post("surveyor", ROLE, PostKind::Post, Some(root));
    assert!(h.store.post_needs_normal_model(hard, ROLE).unwrap());
    let plain = h.post("surveyor", ROLE, PostKind::Post, None);
    let mut started = boundary(&h);
    for _ in 0..4 {
        started.extend(h.tick());
    }
    // The decision's immediate run is separate from the sweep's two parts.
    let parts: Vec<_> = started
        .into_iter()
        .filter(|id| h.row(*id).subject.starts_with("due:S-"))
        .collect();
    assert_eq!(parts.len(), 2, "{:?}", h.rows());
    for id in parts {
        let items = h.store.current_sweep_items(batch(&h, id)).unwrap();
        let names: Vec<_> = items.iter().map(|item| item.name()).collect();
        if model(&h, id).starts_with(CHEAP) {
            assert_eq!(names, [format!("P-{plain}")]);
        } else {
            assert!(model(&h, id).starts_with(NORMAL));
            assert!(names.contains(&format!("P-{hard}")));
            assert!(!names.contains(&format!("P-{plain}")));
        }
    }
}

#[test]
fn a_part_takes_the_cheaper_model_only_when_every_key_names_the_same() {
    for (table, expected) in [
        (one_cheap(), CHEAP),
        (
            entry("reminder", CHEAP) + &entry("alert", "model-b-other"),
            NORMAL,
        ),
        (entry("reminder", CHEAP), NORMAL),
        (String::new(), NORMAL),
    ] {
        let h = shared(&table, 10);
        remind(&h, "water");
        alert(&h, "stall");
        let [id] = boundary(&h).try_into().unwrap();
        assert!(model(&h, id).starts_with(expected), "{table}");
    }
}

#[test]
fn a_marked_reminder_leaves_the_cheaper_run_alone() {
    let h = shared(&one_cheap(), 10);
    let (plain, marked) = (remind(&h, "water"), remind(&h, "judge"));
    h.store.mark_commitment(marked.id, true).unwrap();
    alert(&h, "stall");
    let mut started = boundary(&h);
    started.extend(h.tick());
    let [cheap, own] = started.clone().try_into().unwrap();
    assert!(model(&h, cheap).starts_with(CHEAP));
    assert!(model(&h, own).starts_with(NORMAL));
    assert_eq!(members(&h, &started), [2, 1]);
    assert!(brief(&h, 0).contains(&plain.name()));
    assert!(!brief(&h, 0).contains(&marked.name()));
    assert!(brief(&h, 1).contains(&marked.name()));
}

#[test]
fn all_open_members_can_be_handed_up_by_name() {
    let h = shared(&one_cheap(), 10);
    h.jobs.hold(true);
    let (first, second) = (remind(&h, "water"), remind(&h, "judge"));
    let [id] = boundary(&h).try_into().unwrap();
    let whole = h
        .store
        .hand_up_members(id, "Which design.", &[first.name(), second.name()])
        .unwrap();
    // The whole run is handed up, which the CLI reports as a normal-model run.
    assert!(whole);
    // The same as a hand-up without `--only`: the run carries the line.
    assert_eq!(
        h.store.hand_over(id).unwrap().hand_up.as_deref(),
        Some("Which design.")
    );
}

#[test]
fn a_run_hands_one_member_up_and_keeps_the_others() {
    let h = shared(&one_cheap(), 10);
    h.jobs.hold(true);
    let (kept, hard) = (remind(&h, "water"), remind(&h, "judge"));
    let [id] = boundary(&h).try_into().unwrap();
    let up = |names: &[String]| h.store.hand_up_members(id, "Which design.", names);
    assert!(up(&["C-999".into()]).is_err());
    // A partial hand-up is not the whole run: the run keeps the others.
    assert!(!up(&[hard.name()]).unwrap());
    // The run no longer owes it.
    done(&h, &kept);
    let left = h.store.current_sweep_items(batch(&h, id)).unwrap();
    assert!(left.is_empty(), "{left:?}");
    let mut next = h.tick();
    end(&h, id, true);
    next.extend(h.tick());
    let [next] = next.try_into().unwrap();
    assert!(model(&h, next).starts_with(NORMAL));
    let brief = brief(&h, 1);
    assert!(brief.contains(&hard.name()), "{brief}");
    assert!(brief.contains("Which design."), "{brief}");
    assert!(!brief.contains(&kept.name()), "{brief}");
}

#[test]
fn a_whole_hand_up_takes_what_is_open_to_the_roles_model() {
    let h = shared(&one_cheap(), 10);
    h.jobs.hold(true);
    let (closed, open) = (remind(&h, "water"), remind(&h, "judge"));
    let [id] = boundary(&h).try_into().unwrap();
    done(&h, &closed);
    h.store.hand_up_activation(id, "A ruling.").unwrap();
    end(&h, id, true);
    let [next] = h.tick().try_into().unwrap();
    assert!(model(&h, next).starts_with(NORMAL));
    let brief = &h.jobs.started()[1].brief;
    assert!(brief.contains("What it left open: A ruling."), "{brief}");
    assert!(section(brief, "Subject").contains(&open.name()));
    assert!(!section(brief, "Subject").contains(&closed.name()));
}

#[test]
fn a_failed_handed_up_shared_alert_part_does_not_alert_about_alerts() {
    for answered in [false, true] {
        let h = shared(&one_cheap(), 10);
        h.jobs.hold(true);
        h.jobs.resumable();
        let (_, post) = alert(&h, "stall");
        remind(&h, "other work");
        let [cheap] = boundary(&h).try_into().unwrap();
        h.store.hand_up_activation(cheap, "A ruling.").unwrap();
        end(&h, cheap, true);
        let [normal] = h.tick().try_into().unwrap();
        if answered {
            h.post(ROLE, "", PostKind::Post, Some(post));
        }
        end(&h, normal, false);
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).retry_of, Some(normal));
        h.store
            .end_activation(restart, Exit::Timeout, &Ended::default())
            .unwrap();
        assert!(h.alerts().is_empty());
    }
}

#[test]
fn a_part_records_its_cost_and_member_count_and_shares_its_tokens() {
    let h = shared("", 10);
    h.jobs.use_usage(Usage {
        input_tokens: Some(600),
        cost_usd: Some(0.25),
        ..Usage::default()
    });
    let one = remind(&h, "water");
    remind(&h, "feed");
    alert(&h, "stall");
    let [id] = boundary(&h).try_into().unwrap();
    h.tick();
    let cost = h.store.activation_sweep_cost(&h.row(id)).unwrap().unwrap();
    assert_eq!((cost.members, cost.cost_usd), (3, 0.25));
    assert_eq!(h.store.commitment_tokens(&one).unwrap(), 200);
}

#[test]
fn a_marked_reminder_still_leaves_when_only_overflow_made_the_models_agree() {
    let table =
        entry("reminder", CHEAP) + &entry("alert", "model-b-other") + "subject_max_bytes = 800\n";
    let h = shared(&table, 10);
    let (plain, marked) = (remind(&h, &"a".repeat(300)), remind(&h, &"b".repeat(300)));
    h.store.mark_commitment(marked.id, true).unwrap();
    // The alert comes after both fired, so the size leaves it over.
    h.clock.advance(3 * MINUTE);
    h.store.fire_due().unwrap();
    h.clock.advance(MINUTE);
    let (_, post) = alert(&h, "stall");
    let mut started = boundary(&h);
    for _ in 0..3 {
        started.extend(h.tick());
    }
    assert_eq!(started.len(), 3, "{}", brief(&h, 0));
    for (n, id) in started.iter().enumerate() {
        let brief = brief(&h, n);
        let cheap = model(&h, *id).starts_with(CHEAP);
        if brief.contains(&marked.name()) {
            assert!(model(&h, *id).starts_with(NORMAL), "{brief}");
        }
        if brief.contains(&plain.name()) {
            assert!(cheap, "{brief}");
            assert!(!brief.contains(&marked.name()), "{brief}");
            assert!(!brief.contains(&format!("P-{post}")), "{brief}");
        }
    }
}

#[test]
fn a_run_hands_up_one_match_of_a_repeating_reminder() {
    let h = shared(&one_cheap(), 10);
    h.jobs.hold(true);
    h.store
        .add_repeating_commitment(ROLE, "ticket:*:new", "read it", 30, Some(1_000_000))
        .unwrap();
    ticket(&h.store, "one", &[]);
    ticket(&h.store, "two", &[]);
    let [id] = boundary(&h).try_into().unwrap();
    let matches = |batch: i64| -> Vec<i64> {
        h.store
            .current_sweep_items(batch)
            .unwrap()
            .into_iter()
            .map(|item| match item {
                crate::store::SweepItem::Fire(post, _) => post,
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let [first, second] = matches(batch(&h, id)).try_into().unwrap();
    let up = |name: String| h.store.hand_up_members(id, "Which design.", &[name]);
    up(format!("P-{second}")).unwrap();
    assert_eq!(matches(batch(&h, id)), [first]);
    let mut next = h.tick();
    end(&h, id, true);
    next.extend(h.tick());
    let [next] = next.try_into().unwrap();
    assert!(model(&h, next).starts_with(NORMAL));
    assert_eq!(matches(batch(&h, next)), [second]);
}

#[test]
fn a_parts_tokens_go_only_to_the_members_it_was_launched_with() {
    let h = shared("max_parallel = 1\n", 10);
    h.jobs.use_usage(Usage {
        input_tokens: Some(600),
        ..Usage::default()
    });
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [busy] = h.tick().try_into().unwrap();
    let (kept, closed) = (remind(&h, "water"), remind(&h, "feed"));
    let (gone, _) = alert(&h, "stall");
    assert!(boundary(&h).is_empty());
    done(&h, &closed);
    h.store.close_ticket(gone).unwrap();
    end(&h, busy, true);
    let [id] = h.tick().try_into().unwrap();
    let usage = Ended {
        tokens_in: Some(600),
        ..Ended::default()
    };
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &usage).unwrap();
    assert_eq!(h.store.commitment_tokens(&kept).unwrap(), 600);
    assert_eq!(h.store.commitment_tokens(&closed).unwrap(), 0);
}

#[test]
fn a_repeating_reminder_takes_a_share_for_each_match_in_the_part() {
    let h = shared("", 10);
    let every = h
        .store
        .add_repeating_commitment(ROLE, "ticket:*:new", "read it", 30, Some(1_000_000))
        .unwrap();
    ticket(&h.store, "one", &[]);
    ticket(&h.store, "two", &[]);
    let [id] = boundary(&h).try_into().unwrap();
    let usage = Ended {
        tokens_in: Some(600),
        ..Ended::default()
    };
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &usage).unwrap();
    assert_eq!(h.store.commitment_tokens(&every).unwrap(), 600);
}
