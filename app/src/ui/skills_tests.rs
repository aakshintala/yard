//! `/` in the boxes (console-api.md, The box): where it opens the skills, what it lists, what
//! picks one, and what a box keeps and sends.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::channel::tests::opened as channel_opened;
use super::thread::tests::opened as thread_opened;
use super::{Screen, State, thread};
use crate::client::Method;
use crate::client::skills::{Pack, Skill};
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, compare, element, has, home_settled, press, read, runtime, tap, texts, until,
};

const SIZES: [(f32, f32); 2] = [PHONE, MAC];

fn write(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        match c {
            '\n' => rt.update(|st, _| {
                if let Some(t) = open_thread(st) {
                    t.draft.insert_user("\n");
                }
                thread::keep_draft(st, 10);
            }),
            c => press(rt, Key::Text(c.to_string())),
        }
    }
    rt.frame(1.0 / 60.0);
}

fn open_thread(st: &mut State) -> Option<&mut thread::Thread> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Thread(t) => Some(t),
        _ => None,
    })
}

fn sent(fake: &Fake, path: &str) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(m, url, _)| *m == Method::Json && url.ends_with(path))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn reply_box(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = thread_opened(fake, size, 10);
    until(&mut rt, |_| !super::skills::loading());
    tap(&mut rt, "reply");
    rt.frame(1.0 / 60.0);
    rt
}

fn new_thread_box(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = channel_opened(fake, size, "channel-identities");
    until(&mut rt, |_| !super::skills::loading());
    tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    rt
}

fn reply_sent(rt: &mut Runtime<State>, fake: &Fake) -> Value {
    fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
    tap(rt, "send");
    until(rt, |_| !sent(fake, "/api/topics/10/reply").is_empty());
    sent(fake, "/api/topics/10/reply").remove(0)
}

/// The reply box's words, and the ids of its pills.
fn draft(rt: &mut Runtime<State>) -> (String, Vec<String>) {
    read(rt, |st| {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Thread(t) => Some((
                    t.draft.text.clone(),
                    t.draft.pills().map(|(_, id)| id.to_owned()).collect(),
                )),
                _ => None,
            })
            .expect("a thread is open")
    })
}

#[test]
fn a_slash_opens_the_skills_only_where_a_word_starts_outside_code() {
    for size in SIZES {
        for (before, opens) in [
            ("", true),
            ("see ", true),
            ("line\n", true),
            ("and", false),
            ("src/ui", false),
            ("31/12", false),
            ("https:/", false),
            ("(", false),
            ("`run ", false),
            ("```\n", false),
        ] {
            let fake = Arc::new(Fake::console());
            let mut rt = reply_box(&fake, size);
            write(&mut rt, before);
            write(&mut rt, "/");
            assert_eq!(has(&rt, "reply-panel"), opens, "{size:?} {before:?}");
        }
    }
}

#[test]
fn both_boxes_narrow_the_skills_and_close_on_no_match_or_escape() {
    for size in SIZES {
        for (new, prefix) in [(true, "choice"), (false, "reply-choice")] {
            let fake = Arc::new(Fake::console());
            let mut rt = match new {
                true => new_thread_box(&fake, size),
                false => reply_box(&fake, size),
            };
            let panel = if new { "compose-panel" } else { "reply-panel" };
            let (review, diagnose) = (
                format!("{prefix}-code-review"),
                format!("{prefix}-diagnose"),
            );
            write(&mut rt, "/");
            assert!(has(&rt, &review) && has(&rt, &diagnose), "{size:?}");
            assert!(
                texts(&rt)
                    .iter()
                    .any(|t| t == "Find a bug's cause before changing code.")
            );
            // A name that holds it, and no name or description that does.
            write(&mut rt, "review");
            assert!(has(&rt, &review) && !has(&rt, &diagnose), "{size:?}");
            write(&mut rt, "x");
            assert!(!has(&rt, panel), "{size:?}");
            write(&mut rt, " /");
            assert!(has(&rt, panel), "{size:?}");
            press(&mut rt, Key::Escape);
            rt.frame(1.0 / 60.0);
            assert!(!has(&rt, panel), "{size:?}");
        }
    }
}

#[test]
fn names_that_start_with_the_letters_stand_first() {
    let skill = |name: &str, description: &str| Skill {
        name: name.into(),
        description: description.into(),
        bytes: 1,
    };
    let pack = |configured| Pack {
        configured,
        roles: vec![],
        pipelines: vec![],
        version: None,
        read_at: Some(1),
        skills: vec![
            skill("code-plan", "Review nothing yet"),
            skill("review", "Read a change"),
            skill("other", "Ship it"),
        ],
    };
    super::skills::show_for_tests(Some(pack(true)));
    let names: Vec<String> = super::skills::choices("re")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["review", "code-plan"]);
}

#[test]
fn a_pack_not_read_says_so_and_one_not_set_up_opens_nothing() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/skills", Some(500));
        let mut rt = thread_opened(&fake, size, 10);
        tap(&mut rt, "reply");
        rt.frame(1.0 / 60.0);
        write(&mut rt, "/");
        assert!(texts(&rt).iter().any(|t| t == "Loading skills"), "{size:?}");

        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/skills",
            json!({"configured": false, "version": null, "read_at": null, "skills": []})
                .to_string(),
        );
        for new in [true, false] {
            let mut rt = match new {
                true => new_thread_box(&fake, size),
                false => reply_box(&fake, size),
            };
            write(&mut rt, "/");
            assert!(!has(&rt, "reply-panel") && !has(&rt, "compose-panel"));
        }
    }
}

#[test]
fn a_slash_reads_the_pack_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = reply_box(&fake, MAC);
    fake.serve(
        "/api/skills",
        json!({"configured": true, "version": "2", "read_at": 2,
            "skills": [{"name": "fresh", "description": "New", "bytes": 1}]})
        .to_string(),
    );
    write(&mut rt, "/");
    for _ in 0..200 {
        if has(&rt, "reply-choice-fresh") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "reply-choice-fresh"));
}

#[test]
fn a_reply_sends_each_skill_typed_or_picked_once_and_no_other_word() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = reply_box(&fake, size);
        write(&mut rt, "/diag");
        tap(&mut rt, "reply-choice-diagnose");
        rt.frame(1.0 / 60.0);
        write(&mut rt, "/code-review /diagnose /nothing go");
        let (text, pills) = draft(&mut rt);
        assert_eq!(text, "/diagnose /code-review /diagnose /nothing go");
        // The iPhone's box holds the names as text (app.md, The box on the Mac).
        let drawn: &[&str] = match size == MAC {
            true => &["/diagnose", "/code-review", "/diagnose"],
            false => &[],
        };
        assert_eq!(pills, drawn, "{size:?}");
        let body = reply_sent(&mut rt, &fake);
        assert_eq!(body["text"], json!(text), "{size:?}");
        assert_eq!(body["skills"], json!(["diagnose", "code-review"]));
        assert_eq!(body["tags"], json!([]), "{size:?}");
    }
}

#[test]
fn a_new_thread_can_be_one_skill_alone() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = new_thread_box(&fake, size);
        write(&mut rt, "/");
        match size == MAC {
            true => {
                press(&mut rt, Key::Down);
                press(&mut rt, Key::Enter);
            }
            // The iPhone's Return is a new line: its rows are tapped.
            false => tap(&mut rt, "choice-diagnose"),
        }
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "compose-send");
        until(&mut rt, |_| !sent(&fake, "/api/topics").is_empty());
        let body = sent(&fake, "/api/topics").remove(0);
        assert_eq!(body["text"], json!("/diagnose"), "{size:?} {body}");
        assert_eq!(body["skills"], json!(["diagnose"]), "{size:?} {body}");
        assert_eq!(body["work"], json!("identities"), "{size:?} {body}");
    }
}

#[test]
fn a_pasted_name_and_one_whose_end_was_typed_on_are_text() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = reply_box(&fake, size);
        rt.update(|st, _| {
            open_thread(st).unwrap().draft.insert("/diagnose now ");
            thread::mention::pasted(st, 10);
        });
        write(&mut rt, "/code-review.md");
        let body = reply_sent(&mut rt, &fake);
        assert_eq!(body["text"], json!("/diagnose now /code-review.md"));
        assert_eq!(body.get("skills"), None, "{size:?} {body}");
    }
}

#[test]
fn delete_takes_a_pill_whole_and_a_reopened_draft_keeps_its_skills() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-skill-draft-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let open = |fake: &Arc<Fake>| {
            let mut prefs = rune::prefs::Prefs::at(&file);
            prefs.set("origin", KEPT).unwrap();
            let mut rt = runtime(fake, prefs, size);
            rt.update(|st, _| super::home::refresh(st));
            until(&mut rt, home_settled);
            rt.update(|st, _| thread::open(st, KEPT.into(), 10, "T".into()));
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_))),
            );
            until(&mut rt, |_| !super::skills::loading());
            tap(&mut rt, "reply");
            rt.frame(1.0 / 60.0);
            rt
        };
        let mut rt = open(&fake);
        write(&mut rt, "/code-review and /diagnose ");
        if size == MAC {
            press(&mut rt, Key::Backspace);
            press(&mut rt, Key::Backspace);
            rt.frame(1.0 / 60.0);
            assert_eq!(
                draft(&mut rt),
                ("/code-review and ".into(), vec!["/code-review".into()])
            );
        }
        let before = draft(&mut rt);
        drop(rt);
        let mut rt = open(&fake);
        assert_eq!(draft(&mut rt), before, "{size:?}");
        write(&mut rt, "go");
        let body = reply_sent(&mut rt, &fake);
        let names = match size == MAC {
            true => json!(["code-review"]),
            false => json!(["code-review", "diagnose"]),
        };
        assert_eq!(body["skills"], names, "{size:?} {body}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn a_reopened_new_thread_draft_keeps_its_skills() {
    use super::compose::{Draft, Named};
    let fake = Arc::new(Fake::console());
    for size in SIZES {
        let mut rt = new_thread_box(&fake, size);
        write(&mut rt, "/diagnose go");
        let back = read(&mut rt, |st| {
            let c = st
                .screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Channel(c) => Some(c),
                    _ => None,
                })
                .unwrap();
            let saved = serde_json::to_string(&c.draft.saved()).unwrap();
            let d = Draft::restored(serde_json::from_str(&saved).unwrap());
            (
                d.named().contains(&Named::Skill("diagnose".into())),
                d.edit
                    .pills()
                    .map(|(_, id)| id.to_owned())
                    .collect::<Vec<_>>(),
            )
        });
        let pills: Vec<String> = (size == MAC)
            .then(|| "/diagnose".into())
            .into_iter()
            .collect();
        assert_eq!(back, (true, pills), "{size:?}");
    }
}

#[test]
fn a_refused_skill_keeps_the_draft_and_says_why() {
    let gone = r#"{"ok":false,"error":"No skill `diagnose` in the pack"}"#;
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = reply_box(&fake, size);
        write(&mut rt, "/diagnose go");
        let before = draft(&mut rt);
        fake.answer_writes(422, gone);
        tap(&mut rt, "send");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.error().is_some()),
        );
        rt.frame(1.0 / 60.0);
        assert_eq!(draft(&mut rt), before, "{size:?}");
        let says = |rt: &Runtime<State>| {
            texts(rt)
                .iter()
                .any(|t| t.contains("No skill `diagnose` in the pack"))
        };
        assert!(says(&rt), "{size:?} {:?}", texts(&rt));

        let mut rt = new_thread_box(&fake, size);
        write(&mut rt, "/diagnose go");
        fake.answer_writes(422, gone);
        tap(&mut rt, "compose-send");
        until(&mut rt, |_| !sent(&fake, "/api/topics").is_empty());
        for _ in 0..200 {
            if says(&rt) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            rt.frame(1.0 / 60.0);
        }
        assert!(says(&rt), "{size:?} {:?}", texts(&rt));
        assert!(texts(&rt).iter().any(|t| t.contains("/diagnose go")));
    }
}

fn open_list_draws(size: (f32, f32), at: &str, dark: bool) {
    let fake = Arc::new(Fake::console());
    let mut rt = reply_box(&fake, size);
    rt.set_system_dark(dark);
    write(&mut rt, "/");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let shade = if dark { "dark" } else { "light" };
    compare(&mut rt, &format!("skills-list-{at}-{shade}"));
}

#[test]
fn the_open_list_draws_phone_light() {
    open_list_draws(PHONE, "phone", false);
}

#[test]
fn the_open_list_draws_phone_dark() {
    open_list_draws(PHONE, "phone", true);
}

#[test]
fn the_open_list_draws_mac_light() {
    open_list_draws(MAC, "mac", false);
}

#[test]
fn the_open_list_draws_mac_dark() {
    open_list_draws(MAC, "mac", true);
}

#[test]
fn the_marked_row_of_a_long_list_is_scrolled_into_sight() {
    let fake = Arc::new(Fake::console());
    let skills: Vec<Value> = (10..50)
        .map(|n| json!({"name": format!("skill-{n}"), "description": "One of many", "bytes": 1}))
        .collect();
    fake.serve(
        "/api/skills",
        json!({"configured": true, "version": "1", "read_at": 1, "skills": skills}).to_string(),
    );
    for (new, row) in [(true, "choice-skill-49"), (false, "reply-choice-skill-49")] {
        let mut rt = match new {
            true => new_thread_box(&fake, MAC),
            false => reply_box(&fake, MAC),
        };
        write(&mut rt, "/");
        let shows = |rt: &Runtime<State>| element(rt, row).is_some_and(|e| e.visible == e.rect);
        assert!(!shows(&rt), "{row}");
        press(&mut rt, Key::Up);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(shows(&rt), "{row}");
    }
}
