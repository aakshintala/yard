//! `all` in the owner's post stands for every role configured as it is written (console-api.md,
//! Tags; t-1601): each gets it, is started by it and joins the thread.

use serde_json::{Value, json};

use super::passkey::{Authenticator, enrolled_in};
use super::threads::{ok, refused};
use super::{World, world_with_signed_writes};

/// A role that starts activations, with a daily budget.
const ROLE: &str = "charter = \"charter.md\"\n\
    model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n\
    max_tokens_per_day = 1000000\n";

const ROLES: [&str; 3] = ["flywheel", "surveyor", "switchyard"];

/// A console over roles that yard starts, with the owner signed in.
fn console(name: &str) -> (World, Authenticator) {
    let world = world_with_signed_writes(name, false);
    let mut config = (*world.live.get()).clone();
    let role: crate::config::Role = toml::from_str(ROLE).unwrap();
    config.roles = Some(ROLES.map(|name| (name.to_string(), role.clone())).into());
    world.live.replace(config, world.live.file());
    enrolled_in(world)
}

/// Every configured role is subscribed to thread `id` and started by it once, and post `post`
/// tags each once.
fn reaches_every_role(world: &World, id: i64, post: i64) {
    let mut tags = world.store.post(post).unwrap().tags;
    tags.sort();
    assert_eq!(tags, ROLES);
    let mut subscribers = world.store.subscribers(id).unwrap();
    subscribers.retain(|name| name != "owner");
    subscribers.sort();
    assert_eq!(subscribers, ROLES);
    // A root's addressee is started on the post, which is the thread it opens.
    let subjects = [format!("topic:{id}"), format!("post:{id}")];
    let mut started: Vec<String> = world
        .store
        .activations(None, None)
        .unwrap()
        .into_iter()
        .filter(|a| subjects.contains(&a.subject))
        .map(|a| a.role)
        .collect();
    started.sort();
    assert_eq!(started, ROLES);
}

#[test]
fn a_new_thread_to_all_reaches_starts_and_subscribes_every_role_once() {
    let (world, phone) = console("every-role-new");
    let work = json!({"name": "Eval", "scope": "Measuring."});
    let channel = ok(&world, &phone, "/api/works", work)["slug"].clone();
    let bodies: [Value; 4] = [
        // As `to`, alone and beside a role it holds.
        json!({"text": "Status?", "to": "all"}),
        json!({"text": "Status?", "to": ["surveyor", "all"]}),
        // As a tag, the way a channel's post names its roles.
        json!({"text": "Status?", "work": channel, "tags": ["all"]}),
        json!({"text": "Status?", "work": channel, "tags": ["surveyor", "all"]}),
    ];
    for body in bodies {
        let id = ok(&world, &phone, "/api/topics", body)["topic"]
            .as_i64()
            .unwrap();
        reaches_every_role(&world, id, id);
    }
    // A name that is no role is still refused beside `all`.
    let body = json!({"text": "Status?", "to": ["all", "nobody"]});
    refused(&world, &phone, "/api/topics", body, "400");
}

#[test]
fn a_reply_tagging_all_reaches_starts_and_subscribes_every_role_once() {
    let (world, phone) = console("every-role-reply");
    let work = json!({"name": "Eval", "scope": "Measuring."});
    let channel = ok(&world, &phone, "/api/works", work)["slug"].clone();
    for tags in [json!(["all"]), json!(["surveyor", "all"])] {
        // A channel's thread that already holds one role, so it is not in triage.
        let body = json!({"text": "Notes.", "work": channel, "tags": ["flywheel"]});
        let id = ok(&world, &phone, "/api/topics", body)["topic"]
            .as_i64()
            .unwrap();
        let body = json!({"text": "All of you.", "tags": tags});
        let path = format!("/api/topics/{id}/reply");
        let post = ok(&world, &phone, &path, body)["post"].as_i64().unwrap();
        reaches_every_role(&world, id, post);
    }
}
