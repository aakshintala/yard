//! Tests of the three skills settings screens, through what they show and send.

use std::sync::Arc;
use std::time::Duration;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::*;
use crate::fixtures::{Fake, Passkeys};
use crate::ui::settings::tests::{reach, sent};
use crate::ui_tests::{
    KEPT, MAC, PHONE, click, compare, has, home_and_beside_settled, kept, press, read, runtime,
    texts, until, until_within,
};

const CHIEF: &str = "skills-target-roles.chief.skills";
const BUILD: &str = "skills-target-pipeline.default.build.skills";

fn listed(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    until(&mut rt, home_and_beside_settled(size.0));
    rt.update(|st, _| st.passkey = Arc::new(Passkeys::signing()));
    rt.update(|st, _| open(st));
    // Longer than `until`'s limit: a Mac busy with the whole suite took over 10s to land this read.
    until_within(&mut rt, Duration::from_secs(60), settled);
    rt.frame(1.0 / 60.0);
    rt
}

fn on(fake: &Arc<Fake>, target: &str, size: (f32, f32)) -> Runtime<State> {
    let mut rt = listed(fake, size);
    click(&mut rt, target);
    assert!(has(&rt, "skill-selections"));
    rt
}

fn saved(rt: &mut Runtime<State>) {
    until(
        rt,
        |st| matches!(st.top(), Screen::SkillSelections(s) if !s.busy()),
    );
    rt.frame(1.0 / 60.0);
}

fn shows(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

fn fixture() -> Value {
    serde_json::from_str(crate::fixtures::serve("/api/skills").unwrap()).unwrap()
}

fn write(target: &str, skill: &str, value: &str) -> (String, Value) {
    (
        format!("{KEPT}/api/skills/set"),
        json!({"target": target, "skill": skill, "value": value}),
    )
}

#[test]
fn shows_roles_pipeline_and_empty_collection() {
    let fake = Arc::new(Fake::console());
    let rt = listed(&fake, PHONE);
    for words in [
        "Roles",
        "Chief",
        "example/app, example/service",
        "Build",
        "Code review",
        "1 on · adds about 1,100 tokens",
    ] {
        assert!(shows(&rt, words), "{words}: {:?}", texts(&rt));
    }
    let mut none = fixture();
    none["configured"] = false.into();
    fake.serve("/api/skills", none.to_string());
    let rt = listed(&fake, PHONE);
    assert!(shows(&rt, "No skill collection is set up"));
    assert!(!shows(&rt, "Roles") && !shows(&rt, "Chief"));
}

#[test]
fn a_change_is_sent_at_once_and_the_list_counts_it() {
    let fake = Arc::new(Fake::console());
    let mut after = fixture();
    after["pipelines"][0]["nodes"][0]["skills"] =
        json!({"diagnose": "useful", "code-review": "always"});
    fake.after_write("POST /api/skills/set", "/api/skills", after.to_string());
    let mut rt = on(&fake, BUILD, PHONE);
    click(&mut rt, "skill-code-review-always");
    saved(&mut rt);
    assert_eq!(
        sent(&fake),
        [write(
            "pipeline.default.build.skills",
            "code-review",
            "always"
        )]
    );
    assert!(shows(&rt, "From the next job"), "{:?}", texts(&rt));
    click(&mut rt, "back");
    until(&mut rt, settled);
    rt.frame(1.0 / 60.0);
    assert!(
        shows(&rt, "2 on · adds about 1,100 tokens"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn the_name_of_a_skill_that_is_off_turns_it_on_when_useful() {
    let fake = Arc::new(Fake::console());
    let mut rt = on(&fake, CHIEF, MAC);
    click(&mut rt, "skill-diagnose-name");
    saved(&mut rt);
    // One that is on is not changed by its name.
    click(&mut rt, "skill-code-review-name");
    saved(&mut rt);
    assert_eq!(
        sent(&fake),
        [write("roles.chief.skills", "diagnose", "useful")]
    );
}

#[test]
fn clicking_the_active_choice_sends_no_write() {
    let fake = Arc::new(Fake::console());
    let mut rt = on(&fake, CHIEF, MAC);
    for key in [
        "skill-code-review-useful",
        "skill-diagnose-off",
        "skill-retired-always",
    ] {
        click(&mut rt, key);
        saved(&mut rt);
    }
    assert_eq!(sent(&fake), []);
}

#[test]
fn a_refused_change_goes_back_and_says_why() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(409, r#"{"error":"The config file is read only"}"#);
    fake.hold_writes();
    let mut rt = on(&fake, BUILD, PHONE);
    assert!(shows(&rt, "1 on · adds about 0 tokens"));
    let chosen = |rt: &mut Runtime<State>| {
        read(rt, |st| match st.top() {
            Screen::SkillSelections(s) => s.shown("diagnose"),
            _ => None,
        })
    };
    click(&mut rt, "skill-diagnose-off");
    assert_eq!(chosen(&mut rt).as_deref(), Some("off"));
    fake.release_writes();
    saved(&mut rt);
    assert_eq!(chosen(&mut rt).as_deref(), Some("useful"));
    let said = texts(&rt).join(" ");
    assert!(
        said.contains("diagnose: Not sent: The config file is read only"),
        "{said}"
    );
    assert!(!said.contains("From the next job"));
}

#[test]
fn a_skill_that_left_the_collection_can_only_be_turned_off() {
    let fake = Arc::new(Fake::console());
    let mut after = fixture();
    after["roles"][0]["skills"] = json!({"code-review": "useful"});
    fake.after_write("POST /api/skills/set", "/api/skills", after.to_string());
    let mut rt = on(&fake, CHIEF, MAC);
    assert!(shows(&rt, "Not in the collection"));
    assert!(has(&rt, "skill-retired-always") && !has(&rt, "skill-retired-useful"));
    assert!(!has(&rt, "skill-retired-read"));
    click(&mut rt, "skill-retired-off");
    saved(&mut rt);
    assert_eq!(sent(&fake), [write("roles.chief.skills", "retired", "off")]);
    assert!(!has(&rt, "skill-retired") && shows(&rt, "From the next job"));
}

#[test]
fn the_search_field_narrows_the_list() {
    let fake = Arc::new(Fake::console());
    let mut rt = on(&fake, CHIEF, MAC);
    click(&mut rt, "skill-search");
    for c in "BUG".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "skill-diagnose") && !has(&rt, "skill-code-review"));
    press(&mut rt, Key::Text("zz".into()));
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "No skills match"));
}

#[test]
fn the_skills_screens_match_their_drawings() {
    for (size, device) in [(MAC, "mac"), (PHONE, "phone")] {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            let fake = Arc::new(Fake::console());
            let mut rt = listed(&fake, size);
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            compare(&mut rt, &format!("skills-settings-{device}-{theme}"));
            click(&mut rt, CHIEF);
            compare(&mut rt, &format!("skill-selections-{device}-{theme}"));
            reach(&mut rt, "skill-diagnose-read");
            click(&mut rt, "skill-diagnose-read");
            until(&mut rt, crate::ui::skill_text::settled);
            assert!(shows(&rt, "Diagnose"), "{:?}", texts(&rt));
            compare(&mut rt, &format!("skill-text-{device}-{theme}"));
        }
    }
}
