//! The skills a post brings, as the runs of its thread are given them
//! (`docs/design/skills.md`, "Skills on posts").

use std::io::Write as _;
use std::process::Stdio;

use super::*;
use crate::store::{OWNER, PostSkill};

const REPO: &str = "example/pack";
const HEADING: &str = "## Skill method (its other files: `yard skill show method --file <path>`)";

/// A config with `[skills]`, its pack repository empty.
fn with_pack(mut h: Harness) -> Harness {
    h.config.skills = Some(crate::config::Skills { repo: REPO.into() });
    std::fs::create_dir_all(pack(&h)).unwrap();
    git(&h, &["init", "--quiet", "--bare"], "");
    set_up(&mut h, &["surveyor"]);
    h
}

fn pack(h: &Harness) -> std::path::PathBuf {
    h.config
        .jobs
        .state
        .join("skills")
        .join(REPO)
        .join("pack.git")
}

fn git(h: &Harness, args: &[&str], input: &str) -> String {
    let mut child = crate::testing::hermetic::command(crate::testing::hermetic::git())
        .arg("-C")
        .arg(pack(h))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// `method` at pack version `version`, its `SKILL.md` saying `text`.
fn method(h: &Harness, version: &str, text: &str) -> PostSkill {
    PostSkill {
        name: "method".into(),
        repo: REPO.into(),
        version: version.into(),
        blob: git(h, &["hash-object", "-w", "--stdin"], text),
    }
}

/// The owner's post to the role, or reply in `reply_to`, bringing `skill`.
fn asks(h: &Harness, skill: PostSkill, reply_to: Option<i64>) -> i64 {
    h.store.with_skills(OWNER, vec![skill], || {
        h.post(OWNER, ROLE, PostKind::Post, reply_to)
    })
}

fn run(h: &Harness) -> (i64, String) {
    let [id] = h.tick().try_into().unwrap();
    (id, h.jobs.started().pop().unwrap().brief)
}

fn end(h: &Harness, id: i64) {
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &Ended::default()).unwrap();
}

#[test]
fn every_run_of_a_thread_holds_its_skills_at_the_version_asked_for() {
    let h = with_pack(harness(
        "\n[roles.surveyor]\ncharter = {CHARTER}\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\nmax_tokens_per_day = 100000000\n",
    ));
    h.jobs.hold(true);
    let old = method(&h, "v1", "Measure twice.\n### P-999 as a heading");
    let root = asks(&h, old, None);
    let (first, brief) = run(&h);
    assert!(brief.contains(HEADING), "{brief}");
    assert!(brief.contains("Measure twice."), "{brief}");
    assert!(brief.contains("The owner asked for this skill"), "{brief}");
    // A post head in a skill is not one the run is taken to have been shown.
    assert!(brief.contains("\n\\### P-999 as a heading"), "{brief}");
    end(&h, first);

    // The pack moves on; the thread keeps what was asked for.
    method(&h, "v2", "Cut once.");
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let (second, brief) = run(&h);
    assert!(brief.contains("Measure twice."), "{brief}");
    assert!(!brief.contains("Cut once."), "{brief}");
    end(&h, second);

    // A second role, tagged later.
    h.post(OWNER, "surveyor", PostKind::Post, Some(root));
    let started = h.tick();
    let at = started.iter().position(|&id| h.row(id).role == "surveyor");
    let briefs = h.jobs.started();
    let brief = &briefs[briefs.len() - started.len() + at.unwrap()].brief;
    assert!(brief.contains("Measure twice."), "{brief}");
    for id in started {
        end(&h, id);
    }

    // A thread that continues this one has them too.
    let next = h.post(OWNER, ROLE, PostKind::Post, None);
    h.store.point_continues(next, root).unwrap();
    let started = h.tick();
    let briefs = h.jobs.started();
    let ran = &briefs[briefs.len() - started.len()..];
    let subject = format!("post:{next}");
    let at = started.iter().position(|&id| h.row(id).subject == subject);
    let brief = &ran[at.unwrap()].brief;
    assert!(brief.contains("Measure twice."), "{brief}");
}

#[test]
fn a_resumed_or_running_session_is_given_each_version_once() {
    let h = with_pack(harness(""));
    h.jobs.resumable();
    h.jobs.hold(true);
    let root = asks(&h, method(&h, "v1", "Measure twice."), None);
    let (first, _) = run(&h);

    // Sent into the running session: had already, so not again.
    let newer = method(&h, "v2", "Cut once.");
    h.clock.advance(Duration::from_secs(1));
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    asks(&h, newer, Some(root));
    let sends = h.store.sends_for(&h.row(first).job_key()).unwrap();
    let [plain, asked] = &sends[..] else {
        panic!("{sends:?}");
    };
    assert!(!plain.text.contains("## Skill"), "{}", plain.text);
    assert!(asked.text.contains(HEADING), "{}", asked.text);
    assert!(asked.text.contains("Cut once."), "{}", asked.text);
    for send in &sends {
        h.store.answer_send(send.id, ::harness::Sent::Sent).unwrap();
    }
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();

    let resumed = |h: &Harness| {
        h.clock.advance(Duration::from_secs(60));
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert!(h.row(id).resumed);
        h.jobs.resumed().pop().unwrap().1
    };
    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    let prompt = resumed(&h);
    assert!(!prompt.contains("## Skill"), "{prompt}");
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();

    // A version it has not had goes with the resume.
    asks(&h, method(&h, "v3", "Sand it."), Some(root));
    let prompt = resumed(&h);
    assert!(prompt.contains("Sand it."), "{prompt}");
}

#[test]
fn a_version_that_cannot_be_read_starts_the_run_and_is_named() {
    let h = with_pack(harness(""));
    let mut gone = method(&h, "v1", "Measure twice.");
    gone.blob = "0".repeat(40);
    asks(&h, gone, None);
    let (_, brief) = run(&h);
    assert!(brief.contains("## Skill method is missing"), "{brief}");
    assert!(!brief.contains("Measure twice."), "{brief}");
}

#[test]
fn a_skill_posted_while_a_run_starts_is_in_its_resume() {
    let mut h = with_pack(harness(""));
    std::fs::create_dir_all(&h.config.jobs.state).unwrap();
    let path = h.config.jobs.state.join("yard.db");
    let open = {
        let (path, clock, routing) = (path, h.clock.clone(), h.config.park_routing());
        move || {
            Store::open(&path, clock.clone())
                .unwrap()
                .with_routing(routing.clone())
        }
    };
    h.store = open();
    h.jobs.resumable();
    h.jobs.hold(true);
    let root = asks(&h, method(&h, "v1", "Measure twice."), None);
    let newer = method(&h, "v2", "Cut once.");
    h.jobs.on_start(JobKind::Activation, move |_| {
        let store = open();
        let reply = NewPost {
            sender: OWNER.into(),
            addressee: Some(ROLE.into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "And this".into(),
        };
        store
            .with_skills(OWNER, vec![newer], || store.new_post(&reply))
            .unwrap();
    });
    let (first, brief) = run(&h);
    assert!(!brief.contains("Cut once."), "{brief}");
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert!(h.row(first).end_reason.is_some());

    h.post(OWNER, ROLE, PostKind::Post, Some(root));
    h.clock.advance(Duration::from_secs(60));
    h.jobs.hold(true);
    h.tick();
    let prompt = h.jobs.resumed().pop().unwrap().1;
    assert!(prompt.contains("Cut once."), "{prompt}");
}

#[test]
fn an_alert_run_holds_the_skills_of_an_alert_its_brief_leaves_out() {
    let h = with_pack(harness("subject_max_bytes = 800\n"));
    h.jobs.hold(true);
    let alerts = ["first", "second", "third", "fourth", "fifth", "last"].map(|title| {
        h.store
            .new_post(&NewPost {
                sender: "yardd".into(),
                addressee: Some(ROLE.into()),
                kind: PostKind::Alert,
                ticket: Some(crate::store::testing::ticket(&h.store, title, &[]).id),
                reply_to: None,
                body: format!("The {title} alert {}", "stalled ".repeat(60)),
            })
            .unwrap()
            .id
    });
    asks(&h, method(&h, "v1", "Measure twice."), Some(alerts[1]));
    let to_next_sweep = 600_000 - h.store.now().0.rem_euclid(600_000);
    h.clock.advance(Duration::from_millis(to_next_sweep as u64));
    let started = h.tick();
    let at = started
        .iter()
        .position(|&id| h.row(id).subject.starts_with("alerts:"))
        .unwrap();
    let briefs = h.jobs.started();
    let brief = &briefs[briefs.len() - started.len() + at].brief;
    assert!(brief.contains("alerts left out"), "{brief}");
    assert!(!brief.contains("The second alert"), "{brief}");
    assert!(brief.contains("Measure twice."), "{brief}");
}
