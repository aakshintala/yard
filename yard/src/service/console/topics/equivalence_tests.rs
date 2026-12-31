//! Compare bounded reads to their original full-board implementations.

use super::*;
use crate::store::{Activating, NewPost, NewWork, Started, Subject, YARDD};

const ROLES: [&str; 2] = ["flywheel", "switchyard"];

fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.into(),
            addressee: reply_to.is_none().then(|| to.into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: "A message".into(),
        })
        .unwrap()
        .id
}

fn mixed() -> Store {
    let (store, clock) = crate::store::testing::store();
    let mut routing = crate::store::testing::routing();
    routing.roles = vec!["flywheel".into(), "switchyard".into(), "former".into()];
    for role in ROLES {
        routing.activating.insert(
            role.into(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 4,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
    }
    let store = store.with_routing(routing);
    store
        .open_work(&NewWork {
            slug: "release".into(),
            name: "Release".into(),
            scope: "Ship".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    let ticket = crate::store::testing::ticket(&store, "A ticket", &[]).id;
    for n in 0..80 {
        clock.advance(std::time::Duration::from_secs(1));
        let role = ROLES[n % 2];
        let root = store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: Some(role.into()),
                kind: PostKind::Post,
                ticket: (n % 7 == 0).then_some(ticket),
                reply_to: None,
                body: format!("Thread {n}"),
            })
            .unwrap()
            .id;
        if n % 4 == 0 {
            store.place_topic(root, Some("release"), OWNER).unwrap();
        }
        let reply = post(&store, role, "", Some(root));
        if n % 11 != 0 {
            store.resolve_topic(root, YARDD, None).unwrap();
        }
        match n % 3 {
            0 => {
                post(&store, role, "", Some(root));
            } // closed unread, after settling
            1 => {
                store.mark_read(root, root).unwrap();
            } // closed behind, not unread
            _ => {
                store.mark_read(root, reply).unwrap();
            }
        }
        if n == 2 {
            let job = store
                .start_activation(
                    role,
                    Subject::parse(&format!("post:{reply}")).unwrap(),
                    OWNER,
                )
                .unwrap();
            store
                .mark_running(
                    job.id,
                    &Started {
                        key: "working-closed".into(),
                        ..Started::default()
                    },
                )
                .unwrap();
        }
        if n == 5 {
            clock.advance(std::time::Duration::from_secs(1));
            store.react(root, role, "👍").unwrap();
        }
    }
    // A Direct role no longer in the console's configured roles belongs to General.
    let former = post(&store, OWNER, "former", None);
    store.resolve_topic(former, YARDD, None).unwrap();
    // Ownerless roots, including an ended yardd notice and a live question.
    post(&store, "flywheel", "switchyard", None);
    let notice = store
        .new_post(&NewPost {
            sender: YARDD.into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "A notice".into(),
        })
        .unwrap()
        .id;
    store.resolve_topic(notice, YARDD, None).unwrap();
    store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: None,
            body: "A question".into(),
        })
        .unwrap();
    let top = post(&store, OWNER, "flywheel", None);
    post(&store, "flywheel", "", Some(top));
    store.rename_topic(top, OWNER, "Conversation").unwrap();
    store
}

#[test]
fn lists_match_full_scan_with_channel_facts_and_two_pages() {
    let store = mixed();
    for state in ["open", "closed", "any"] {
        for filter in [
            "",
            "all=1",
            "role=flywheel",
            "role=absent",
            "role=",
            "ticket=t-1",
            "ticket=bad",
            "needs=1",
            "work=release",
            "general=1",
            "general=1&all=1",
            "role=flywheel&work=release",
            "role=flywheel&general=1",
        ] {
            for order in ["", "order=started"] {
                let text = format!("state={state}&{filter}&{order}");
                let mut query = Query::parse(&text).unwrap();
                for _ in 0..2 {
                    let old = read_legacy::list(&store, &ROLES, &query).unwrap();
                    let mut new = list(&store, &ROLES, &query).unwrap();
                    // The full-board read counted no total.
                    let total = new.as_object_mut().unwrap().remove("total");
                    let whole =
                        state == "any" && ["role=flywheel", "role=absent"].contains(&filter);
                    assert_eq!(total.is_some(), whole, "{text}");
                    assert_eq!(new, old, "{text}, before {:?}", query.before);
                    let Some(before) = old["next_before"].as_i64() else {
                        break;
                    };
                    query.before = Some(before);
                }
            }
        }
    }
}

#[test]
fn direct_matches_full_scan_with_closed_working_and_direct_threads() {
    let store = mixed();
    let roles = ["flywheel", "switchyard", "absent"];
    for role in roles {
        let mut before = None;
        for _ in 0..2 {
            let old = read_legacy::direct(&store, &roles, role, before)
                .unwrap()
                .unwrap();
            let new = direct(&store, &roles, role, before).unwrap().unwrap();
            assert_eq!(new, old, "{role}, before {before:?}");
            if role == "flywheel" {
                assert!(
                    new["activity"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|entry| entry["state"] == "working")
                );
            }
            let Some(next) = old["next_before"].as_i64() else {
                break;
            };
            before = Some(next);
        }
    }
}

#[test]
fn inbox_keeps_long_post_text_and_fitted_lines() {
    let (store, _) = crate::store::testing::store();
    let body = format!("{}é{}", "x".repeat(136), "detail ".repeat(600));
    let root = store
        .new_post(&NewPost {
            sender: OWNER.into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: body.clone(),
        })
        .unwrap()
        .id;
    store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: body.clone(),
        })
        .unwrap();
    let page = inbox::inbox(&store, &ROLES).unwrap();
    assert_eq!(page["needs"], json!([]));
    assert_eq!(page["unread"].as_array().unwrap().len(), 1);
    let row = &page["unread"][0];
    let fitted = format!("{}…", "x".repeat(136));
    assert_eq!(row["id"], root);
    assert_eq!(row["title"], fitted);
    assert_eq!(row["headline"], fitted);
    assert_eq!(row["last"], json!({"by": "flywheel", "line": fitted}));
    assert_eq!(row["root_text"], &body[..ROOT_TEXT_MAX]);
    assert_eq!(row["root_more"], true);
    assert_eq!(row["replies"], 1);
    assert_eq!(row["place"], "flywheel");
    assert_eq!(row["unread"], true);
}

#[test]
fn mark_matches_full_scan_including_closed_behind_and_repeat() {
    for name in ["release", "general", "role:flywheel", "role:switchyard"] {
        let (old, new) = (mixed(), mixed());
        for repeat in 0..2 {
            let old_count = channel::mark_legacy(&old, &ROLES, channel::Channel::of(name)).unwrap();
            let new_count = channel::mark(&new, &ROLES, channel::Channel::of(name)).unwrap();
            assert_eq!(new_count, old_count, "{name}");
            assert_eq!(new.reads().unwrap(), old.reads().unwrap(), "{name}");
            if repeat == 1 {
                assert_eq!(new_count, Some(0), "{name}");
            }
        }
    }
}
