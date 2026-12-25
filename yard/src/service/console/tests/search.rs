//! `GET /api/search` and `GET /api/topics/{id}?q=` through a socket
//! (console-api.md, Search; ticket 41).

use std::time::Duration;

use super::tickets::{fixture, json_of, ticket};
use super::*;
use crate::store::{NewPost, NewWork, PostKind};

fn post(world: &World, sender: &str, to: Option<&str>, reply_to: Option<i64>, body: &str) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: to.map(str::to_string),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

fn open_work(world: &World, slug: &str) {
    world
        .store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: format!("The {slug} channel"),
            scope: format!("All of {slug}."),
            keeper: None,
            by: "surveyor".to_string(),
        })
        .unwrap();
}

/// A role's post placed in `work`.
fn placed(world: &World, work: &str, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            },
            &[],
            Some(work),
            None,
        )
        .unwrap()
        .id
}

fn search(world: &World, query: &str) -> Value {
    json_of(world, &format!("/api/search?{query}"))
}

/// The results' ids: a thread's root as a number, a ticket's as `t-<n>`.
fn ids(answer: &Value) -> Vec<String> {
    answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| match &result["id"] {
            Value::String(id) => id.clone(),
            id => id.to_string(),
        })
        .collect()
}

fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn a_search_gives_the_two_shapes_of_the_fixture_and_no_state_or_muted_on_a_thread() {
    let world = world("search-shapes", Duration::from_secs(5));
    let root = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "Can the merge queue move to the box?",
    );
    post(
        &world,
        "surveyor",
        None,
        Some(root),
        "The box has room for the merge queue.",
    );
    let id = ticket(
        &world,
        "example/yard",
        "Merge queue on the box",
        "Move it.",
        None,
    );
    let answer = search(&world, "q=merge+queue");
    let mut found = ids(&answer);
    found.sort();
    assert_eq!(found, [root.to_string(), id.to_string()]);
    assert_eq!(answer["next_before"], Value::Null);
    let shapes = fixture("search.json");
    let shape = |kind: &str| {
        shapes["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|result| result["kind"] == kind)
            .unwrap()
            .clone()
    };
    let results = answer["results"].as_array().unwrap();
    let of = |kind: &str| {
        results
            .iter()
            .find(|result| result["kind"] == kind)
            .unwrap()
    };
    let (ticket_result, topic) = (of("ticket"), of("topic"));
    assert_eq!(keys(topic), keys(&shape("topic")), "{topic}");
    assert_eq!(keys(&topic["place"]), keys(&shape("topic")["place"]));
    assert_eq!(keys(&topic["line"]), keys(&shape("topic")["line"]));
    assert_eq!(
        keys(ticket_result),
        keys(&shape("ticket")),
        "{ticket_result}"
    );
    assert!(topic.get("state").is_none() && topic.get("muted").is_none());
    assert_eq!(topic["kind"], "topic");
    assert_eq!(topic["title"], "Can the merge queue move to the box?");
    assert_eq!(topic["matches"], 2);
    assert_eq!(topic["in_title"], true);
    assert_eq!(topic["place"]["kind"], "role");
    assert_eq!(topic["place"]["name"], "surveyor");
    assert_eq!(topic["line"]["sender"], "surveyor");
    assert!(
        topic["line"]["text"]
            .as_str()
            .unwrap()
            .contains("merge queue"),
        "{topic}"
    );
    assert_eq!(ticket_result["state"], "open");
    assert_eq!(ticket_result["in_title"], true);
    assert_eq!(ticket_result["line"], Value::Null);
    // A ticket matched by its body carries the body's line.
    let answer = search(&world, "q=move+it");
    let found = answer["results"].as_array().unwrap();
    let ticket_result = found
        .iter()
        .find(|result| result["kind"] == "ticket")
        .unwrap();
    assert_eq!(ticket_result["in_title"], false);
    assert!(ticket_result["line"].as_str().unwrap().contains("Move"));
}

#[test]
fn standing_root_hidden_words_are_not_search_results() {
    let world = world("search-standing-hidden", Duration::from_secs(5));
    world.store.open_standing_topic("flywheel").unwrap();
    let answer = search(&world, "q=standing+topic");
    assert!(ids(&answer).is_empty(), "hidden root matched: {answer}");
}

/// Each kind of thread result carries its own place (t-1947): the
/// conversation with a role is `direct`, and a message inside it, found by
/// its own word, is placed with the role.
#[test]
fn each_kind_of_result_has_its_place_and_a_conversation_itself_is_direct() {
    let world = world("search-places", Duration::from_secs(5));
    open_work(&world, "eval");
    let standing = world.store.open_standing_topic("flywheel").unwrap();
    let channel = placed(&world, "eval", "The marmoset in the channel.");
    let general = post(
        &world,
        "flywheel",
        Some("surveyor"),
        None,
        "The marmoset between roles.",
    );
    let direct = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "The marmoset for one role.",
    );
    let message = post(
        &world,
        "owner",
        None,
        Some(standing),
        "The marmoset in the conversation.",
    );
    post(
        &world,
        "flywheel",
        None,
        Some(message),
        "An ocelot in its thread.",
    );
    let places = |query: &str| {
        let answer = search(&world, query);
        let mut places: Vec<(i64, Value)> = answer["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|result| (result["id"].as_i64().unwrap(), result["place"].clone()))
            .collect();
        places.sort_by_key(|(id, _)| *id);
        places
    };
    let role = |name: &str| json!({"kind": "role", "name": name, "slug": null, "hidden": false});
    assert_eq!(
        places("q=marmoset"),
        [
            (
                channel,
                json!({"kind": "work", "name": "The eval channel", "slug": "eval", "hidden": false})
            ),
            (
                general,
                json!({"kind": "general", "name": "General", "slug": null, "hidden": false})
            ),
            (direct, role("surveyor")),
            (message, role("flywheel")),
        ]
    );
    // A reply's word finds the thread it is in, inside the conversation.
    assert_eq!(places("q=ocelot"), [(message, role("flywheel"))]);
    assert_eq!(
        places("q=marmoset&in=role%3Aflywheel"),
        [(message, role("flywheel"))]
    );
    // Only a title a rename stored finds the conversation itself.
    world
        .store
        .rename_topic(standing, "owner", "Heron plans")
        .unwrap();
    for query in ["q=heron", "q=heron&in=role%3Aflywheel"] {
        let answer = search(&world, query);
        assert_eq!(ids(&answer), [standing.to_string()], "{answer}");
        let result = &answer["results"][0];
        assert_eq!(
            result["place"],
            json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false})
        );
        assert_eq!(result["title"], "flywheel");
        assert_eq!(result["line"]["text"], "Heron plans");
        assert_eq!(result["in_title"], true);
    }
    assert!(ids(&search(&world, "q=standing+topic")).is_empty());
}

#[test]
fn every_word_must_match_the_last_as_a_prefix_without_case_or_accents() {
    let world = world("search-words", Duration::from_secs(5));
    let cafe = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "The Café opens late on Fridays.",
    );
    post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "The cafe is closed.",
    );
    world
        .store
        .insert_old_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: None,
            kind: PostKind::Event,
            ticket: None,
            reply_to: Some(cafe),
            body: "zebrafish event".to_string(),
        })
        .unwrap();
    assert_eq!(ids(&search(&world, "q=cafe+fri")), [cafe.to_string()]);
    assert_eq!(
        ids(&search(&world, "q=CAF%C3%89+OPENS")),
        [cafe.to_string()]
    );
    assert_eq!(
        ids(&search(&world, "q=cafe+fridays+monday")),
        Vec::<String>::new()
    );
    assert!(
        ids(&search(&world, "q=zebrafish")).is_empty(),
        "an event is not searched"
    );
    // Under 2 bytes, punctuation only, operators and quotes: no error.
    for query in ["q=c", "q=", "", "q=%22%2A%28%29%22", "q=%22%22+-+%2A"] {
        let answer = search(&world, query);
        assert!(ids(&answer).is_empty(), "{query}: {answer}");
    }
    let near = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "Not this, or that.",
    );
    assert_eq!(
        ids(&search(&world, "q=%22NOT%22+OR+th%2A")),
        [near.to_string()]
    );
    assert_eq!(
        ids(&search(&world, "q=NEAR%28not+or%29")),
        Vec::<String>::new()
    );
    let answer = owner_get(&world, &format!("/api/search?q={}", "x".repeat(201)));
    assert_eq!(status(&answer), "400");
}

#[test]
fn kind_in_and_from_narrow_and_in_or_from_leave_tickets_out() {
    let world = world("search-narrow", Duration::from_secs(5));
    open_work(&world, "eval");
    let channel = placed(&world, "eval", "Rollout plan for the eval harness.");
    let direct = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "Rollout plan, the short one.",
    );
    // Between two roles, without the owner: General.
    let general = post(
        &world,
        "flywheel",
        Some("surveyor"),
        None,
        "Rollout plan for everyone.",
    );
    let general_reply = post(
        &world,
        "surveyor",
        None,
        Some(general),
        "Seen the rollout plan.",
    );
    assert!(general_reply > general);
    let id = ticket(&world, "example/yard", "Rollout plan", "", None);
    let found = |query: &str| {
        let mut ids = ids(&search(&world, &format!("q=rollout+plan&{query}")));
        ids.sort();
        ids
    };
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };
    assert_eq!(
        found(""),
        sorted(vec![
            channel.to_string(),
            direct.to_string(),
            general.to_string(),
            id.to_string()
        ])
    );
    assert_eq!(found("kind=ticket"), [id.to_string()]);
    assert_eq!(
        found("kind=topic"),
        sorted(vec![
            channel.to_string(),
            direct.to_string(),
            general.to_string()
        ])
    );
    assert_eq!(found("in=eval"), [channel.to_string()]);
    assert_eq!(found("in=general"), [general.to_string()]);
    assert_eq!(found("in=role%3Asurveyor"), [direct.to_string()]);
    assert_eq!(found("kind=ticket&in=eval"), Vec::<String>::new());
    // From: only that sender's posts; the title is not searched for it.
    assert_eq!(found("from=surveyor"), [general.to_string()]);
    assert_eq!(
        found("from=flywheel"),
        sorted(vec![channel.to_string(), general.to_string()])
    );
    assert_eq!(found("from=owner"), [direct.to_string()]);
    for (query, name) in [
        ("kind=thread", "kind"),
        ("in=nowhere", "in"),
        ("in=role%3Anobody", "in"),
        ("from=nobody", "from"),
        ("before=x", "before"),
    ] {
        let answer = owner_get(&world, &format!("/api/search?q=rollout&{query}"));
        assert_eq!(status(&answer), "400", "{query}");
        let value: Value = serde_json::from_str(body(&answer)).unwrap();
        assert_eq!(value["error"], name, "{query}");
    }
}

#[test]
fn title_matches_come_first_and_45_results_page_by_before() {
    let world = world("search-pages", Duration::from_secs(5));
    let mut titled = Vec::new();
    let mut untitled = Vec::new();
    for n in 0..45 {
        match n % 3 {
            0 => untitled.push(
                post(
                    &world,
                    "owner",
                    Some("surveyor"),
                    None,
                    &format!("Note {n}\nThe lighthouse keeper writes."),
                )
                .to_string(),
            ),
            1 => titled.push(
                post(
                    &world,
                    "owner",
                    Some("surveyor"),
                    None,
                    &format!("Lighthouse keeper note {n}"),
                )
                .to_string(),
            ),
            _ => titled.push(
                ticket(
                    &world,
                    "example/yard",
                    &format!("Lighthouse keeper {n}"),
                    "",
                    None,
                )
                .to_string(),
            ),
        }
    }
    // Same activity time in a test clock: newest written first by id, a
    // thread before a ticket.
    let newest_first = |ids: &mut Vec<String>| ids.reverse();
    newest_first(&mut titled);
    newest_first(&mut untitled);
    let mut seen = Vec::new();
    let mut pages = Vec::new();
    let mut path = "q=lighthouse+keep".to_string();
    loop {
        let page = search(&world, &path);
        let got = ids(&page);
        pages.push(got.len());
        seen.extend(got);
        match page["next_before"].as_str() {
            Some(before) => path = format!("q=lighthouse+keep&before={before}"),
            None => break,
        }
    }
    assert_eq!(pages, [20, 20, 5]);
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 45, "none repeated");
    assert_eq!(titled.len(), 30);
    // Every title match is before every other result.
    let first_untitled = seen.iter().position(|id| untitled.contains(id)).unwrap();
    assert!(seen[..first_untitled].iter().all(|id| titled.contains(id)));
    assert!(
        seen[first_untitled..]
            .iter()
            .all(|id| untitled.contains(id))
    );
    assert_eq!(seen[first_untitled..], untitled[..]);
}

/// A clock set back gives later posts and events earlier times. The latest
/// activity is still the latest time, not the time of the last one written.
#[test]
fn a_clock_set_back_does_not_lower_a_result() {
    let world = world("search-clock-back", Duration::from_secs(5));
    let start = world.clock.now().0;
    let at = |minutes: i64| {
        world
            .clock
            .step(crate::types::Timestamp(start + minutes * 60_000));
    };
    let noted = |id, n: i64| {
        let noted = serde_json::json!({ "n": n });
        world
            .store
            .append_event(id, "history.noted", &noted)
            .unwrap();
    };
    let to = Some("surveyor");
    let replied = post(&world, "owner", to, None, "Zebra replied to");
    let worked = ticket(&world, "example/yard", "Zebra worked on", "", None);
    let quiet = post(&world, "owner", to, None, "Zebra quiet");
    let unworked = ticket(&world, "example/yard", "Zebra unworked", "", None);
    at(50);
    post(&world, "surveyor", None, Some(quiet), "Then this.");
    at(40);
    noted(unworked, 1);
    at(60);
    let root_latest = post(&world, "owner", to, None, "Zebra before the step");
    at(90);
    post(&world, "surveyor", None, Some(replied), "The latest.");
    at(80);
    noted(worked, 1);
    // The clock is set back, and both go on.
    at(10);
    post(&world, "surveyor", None, Some(replied), "Written last.");
    noted(worked, 2);
    // A root is its thread's latest when every reply has an earlier time.
    at(-10);
    post(
        &world,
        "surveyor",
        None,
        Some(root_latest),
        "Before the root.",
    );

    let page = search(&world, "q=zebra");
    let order = [
        replied.to_string(),
        worked.to_string(),
        root_latest.to_string(),
        quiet.to_string(),
        unworked.to_string(),
    ];
    assert_eq!(ids(&page), order);
}

#[test]
fn an_unsubscribed_thread_and_a_hidden_channels_thread_are_found() {
    let world = world("search-hidden", Duration::from_secs(5));
    open_work(&world, "eval");
    let hidden = placed(&world, "eval", "Quartz gauge drifts in the eval.");
    world.store.set_hidden("eval", true, "owner").unwrap();
    let alone = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "Quartz gauge, again.",
    );
    world.store.unsubscribe_topic(alone, "owner").unwrap();
    let answer = search(&world, "q=quartz+gauge");
    let mut found = ids(&answer);
    found.sort();
    let mut expected = vec![hidden.to_string(), alone.to_string()];
    expected.sort();
    assert_eq!(found, expected);
    let result = |id: i64| {
        answer["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|result| result["id"] == id)
            .unwrap()
            .clone()
    };
    let channel = result(hidden);
    assert_eq!(channel["place"]["kind"], "work");
    assert_eq!(channel["place"]["slug"], "eval");
    assert_eq!(channel["place"]["hidden"], true);
    assert_eq!(result(alone)["place"]["hidden"], false);
    for result in answer["results"].as_array().unwrap() {
        assert!(
            result.get("state").is_none() && result.get("muted").is_none(),
            "{result}"
        );
    }
}

#[test]
fn a_thread_read_with_q_lists_its_matching_posts_oldest_first() {
    let world = world("search-thread", Duration::from_secs(5));
    let root = post(
        &world,
        "owner",
        Some("surveyor"),
        None,
        "Where does the walrus sleep?",
    );
    let other = post(&world, "surveyor", None, Some(root), "Nobody knows.");
    let walrus = post(
        &world,
        "surveyor",
        None,
        Some(root),
        "The walrus sleeps on ice.",
    );
    let thread = json_of(&world, &format!("/api/topics/{root}?q=walrus"));
    assert_eq!(thread["matches"], json!([root, walrus]));
    let thread = json_of(&world, &format!("/api/topics/{root}?q=nobody+kn"));
    assert_eq!(thread["matches"], json!([other]));
    let thread = json_of(&world, &format!("/api/topics/{root}?q=w"));
    assert_eq!(thread["matches"], json!([]));
    let thread = json_of(&world, &format!("/api/topics/{root}"));
    assert!(thread.get("matches").is_none());
}
