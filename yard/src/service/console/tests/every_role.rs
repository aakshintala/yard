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

/// A console over [`ROLES`], which yard starts, with the owner signed in.
fn console(name: &str) -> (World, Authenticator) {
    let world = world_with_signed_writes(name, false);
    configure(&world, &ROLES);
    enrolled_in(world)
}

/// Puts a config with `roles`, and no other role, in force, as a reload does.
fn configure(world: &World, roles: &[&str]) {
    let mut config = (*world.live.get()).clone();
    let role: crate::config::Role = toml::from_str(ROLE).unwrap();
    let roles = roles.iter().map(|name| (name.to_string(), role.clone()));
    config.roles = Some(roles.collect());
    world.live.replace(config, world.live.file());
}

/// The activations of thread `id`, each with its role. A root's addressee is started on the post,
/// which is the thread it opens.
fn activations(world: &World, id: i64) -> Vec<(i64, String)> {
    let subjects = [format!("topic:{id}"), format!("post:{id}")];
    let all = world.store.activations(None, None).unwrap();
    all.into_iter()
        .filter(|a| subjects.contains(&a.subject))
        .map(|a| (a.id, a.role))
        .collect()
}

/// Ends what thread `id` has started so far, so that a later post has to start each role anew,
/// and gives the ids.
fn end_started(world: &World, id: i64) -> Vec<i64> {
    let ids: Vec<i64> = activations(world, id).into_iter().map(|(a, _)| a).collect();
    for a in &ids {
        // One ended by an earlier call stays as it is.
        let _ = world.store.stop_activation(*a);
    }
    ids
}

/// Post `post` of thread `id` tags each of `roles` once, they are the thread's subscribers, and
/// each has one activation there that is not in `before`.
fn reaches(world: &World, id: i64, post: i64, roles: &[&str], before: &[i64]) {
    let mut tags = world.store.post(post).unwrap().tags;
    tags.sort();
    assert_eq!(tags, roles);
    let mut subscribers = world.store.subscribers(id).unwrap();
    subscribers.retain(|name| name != "owner");
    subscribers.sort();
    assert_eq!(subscribers, roles);
    let mut started = activations(world, id);
    started.retain(|(a, _)| !before.contains(a));
    let mut started: Vec<String> = started.into_iter().map(|(_, role)| role).collect();
    started.sort();
    assert_eq!(started, roles);
}

/// The thread `body` opens.
fn opened(world: &World, phone: &Authenticator, body: Value) -> i64 {
    let reply = ok(world, phone, "/api/topics", body);
    reply["topic"].as_i64().unwrap()
}

/// The post `body` adds to thread `id`.
fn replied(world: &World, phone: &Authenticator, id: i64, body: Value) -> i64 {
    let reply = ok(world, phone, &format!("/api/topics/{id}/reply"), body);
    reply["post"].as_i64().unwrap()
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
        let id = opened(&world, &phone, body);
        reaches(&world, id, id, &ROLES, &[]);
    }
    // Naming two of three roles must not deliver to or start the third.
    let id = opened(
        &world,
        &phone,
        json!({"text": "Both of you?", "to": ["flywheel", "switchyard"]}),
    );
    reaches(&world, id, id, &["flywheel", "switchyard"], &[]);
    assert_eq!(world.store.post(id).unwrap().addressee, "flywheel");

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
        let id = opened(&world, &phone, body);
        // The role that is subscribed already is done with the root: only the reply can start it.
        let before = end_started(&world, id);
        assert_eq!(before.len(), 1);
        let body = json!({"text": "All of you.", "tags": tags});
        let post = replied(&world, &phone, id, body);
        reaches(&world, id, post, &ROLES, &before);
    }
}

#[test]
fn all_is_the_roles_configured_at_the_write_and_no_later_one() {
    let (world, phone) = console("every-role-roster");
    let work = json!({"name": "Eval", "scope": "Measuring."});
    let channel = ok(&world, &phone, "/api/works", work)["slug"].clone();
    let to_all = || json!({"text": "Status?", "work": channel, "tags": ["all"]});
    let old = opened(&world, &phone, to_all());
    reaches(&world, old, old, &ROLES, &[]);

    // A role added after the post is not brought in, by the reload or by a later plain reply.
    let more = ["atlas", "flywheel", "surveyor", "switchyard"];
    configure(&world, &more);
    reaches(&world, old, old, &ROLES, &[]);
    let before = end_started(&world, old);
    replied(&world, &phone, old, json!({"text": "Any news?"}));
    reaches(&world, old, old, &ROLES, &before);

    // The next `all` has it, in a new thread and in a reply.
    let new = opened(&world, &phone, to_all());
    reaches(&world, new, new, &more, &[]);
    let before = end_started(&world, old);
    let post = replied(
        &world,
        &phone,
        old,
        json!({"text": "All.", "tags": ["all"]}),
    );
    reaches(&world, old, post, &more, &before);

    // A role that is gone at the write is not named.
    configure(&world, &ROLES);
    let last = opened(&world, &phone, to_all());
    reaches(&world, last, last, &ROLES, &[]);
}
