//! The thread reads and writes of console-api.md ticket 15 through a
//! socket: `GET /api/nav`, the thread list's queries, a thread, Direct, and
//! the writes that start, place, mute and continue a thread and open a
//! piece of work or a stream, each in its tier.

use std::collections::BTreeSet;

use super::passkey::{Authenticator, enrolled_with, request, send_with};
use super::tickets::{fixture, json_of};
use super::*;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::{JobKind, JobOutput, JobState};
use crate::store::{NewPost, NewWork, PostKind, Pressed, SummaryEnd};

/// `body` posted as JSON to `path` in `phone`'s session: the status and the
/// JSON reply.
fn write(world: &World, phone: &Authenticator, path: &str, body: &Value) -> (String, Value) {
    let answer = request(
        world.addr,
        Some(&phone.session),
        "POST",
        path,
        &body.to_string(),
        None,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// `body` posted to `path` with a one-use challenge asked for it first, as
/// the app presses a button with `signed_writes` off: the status and reply.
pub(super) fn pressed(
    world: &World,
    phone: &Authenticator,
    path: &str,
    body: &str,
) -> (String, Value) {
    let asked = json!({"method": "POST", "path": path, "body": body});
    let (code, challenge) = write(world, phone, "/auth/challenge", &asked);
    assert_eq!(code, "200", "{challenge}");
    let header = format!(
        "X-Yard-Challenge: {}\r\n",
        challenge["id"].as_str().unwrap()
    );
    let answer = send_with(
        world.addr,
        Some(&phone.session),
        "POST",
        path,
        body,
        &header,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// As [`write`], asserting 200: the reply.
fn ok(world: &World, phone: &Authenticator, path: &str, body: Value) -> Value {
    let (code, value) = write(world, phone, path, &body);
    assert_eq!(code, "200", "{path} {body}: {value}");
    value
}

/// As [`write`], asserting the refusal's status and its `error`.
fn refused(world: &World, phone: &Authenticator, path: &str, body: Value, code: &str) {
    let (got, value) = write(world, phone, path, &body);
    assert_eq!(got, code, "{path} {body}: {value}");
    assert_eq!(value["ok"], false, "{value}");
    assert!(value["error"].as_str().is_some_and(|e| !e.is_empty()));
}

/// `value` with only the fields `keys`.
fn only(value: &Value, keys: &[&str]) -> Value {
    keys.iter()
        .map(|key| (key.to_string(), value[*key].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// A path with a role's name under `roles` made `*`, so the fixtures'
/// roles and the test config's compare.
fn any_role(paths: BTreeSet<String>) -> BTreeSet<String> {
    paths
        .into_iter()
        .map(|path| match path.split_once('.') {
            Some(("roles", rest)) => match rest.split_once('.') {
                Some((_, tail)) => format!("roles.*.{tail}"),
                None => "roles.*".to_string(),
            },
            _ => path,
        })
        .collect()
}

fn post(sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind,
        ticket: None,
        reply_to,
        body: body.to_string(),
    }
}

fn reply(world: &World, sender: &str, to: i64, body: &str) -> i64 {
    let new = NewPost {
        addressee: None,
        ..post(sender, "all", PostKind::Reply, Some(to), body)
    };
    world.store.new_post(&new).unwrap().id
}

fn question(title: &str) -> String {
    json!({
        "topic": "yard",
        "keep_list": false,
        "title": title,
        "context": ["One fact."],
        "options": [
            {"key": "A", "label": "Yes", "recommended": true, "for": ["Quick."], "against": ["None."]},
            {"key": "B", "label": "No", "recommended": false, "body": ["Slower, and nothing breaks."]},
        ],
        "recommendation": "A.",
    })
    .to_string()
}

fn open_work(world: &World, slug: &str, keeper: Option<&str>) {
    world
        .store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: slug.to_string(),
            scope: format!("All of {slug}."),
            keeper: keeper.map(str::to_string),
            by: "surveyor".to_string(),
        })
        .unwrap();
}

/// A role's thread, placed in `work` with `key` when given.
fn placed(world: &World, sender: &str, to: &str, work: &str, key: Option<&str>, body: &str) -> i64 {
    world
        .store
        .new_post_placed(
            &post(sender, to, PostKind::Note, None, body),
            &[],
            &[],
            Some(work),
            key,
        )
        .unwrap()
        .id
}

fn ids(list: &Value) -> Vec<i64> {
    list["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| topic["id"].as_i64().unwrap())
        .collect()
}

/// Every field path in `value`, over every element of every array.
fn paths(value: &Value, at: &str, into: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (name, value) in map {
                let path = format!("{at}{name}");
                paths(value, &format!("{path}."), into);
                into.insert(path);
            }
        }
        Value::Array(list) => {
            for value in list {
                paths(value, &format!("{at}[]."), into);
            }
        }
        _ => {}
    }
}

fn paths_of<'a>(values: impl IntoIterator<Item = &'a Value>) -> BTreeSet<String> {
    let mut into = BTreeSet::new();
    for value in values {
        paths(value, "", &mut into);
    }
    into
}

fn fixtures(dir: &str) -> Vec<Value> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("console/fixtures");
    let mut names: Vec<String> = std::fs::read_dir(root.join(dir))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
        .iter()
        .map(|name| fixture(&format!("{dir}/{name}")))
        .collect()
}

/// A board with a thread of each sort, written as the owner would through
/// the console where the console writes it.
#[test]
fn thread_reads_have_every_field_of_the_screens_fixtures() {
    let (world, phone) = enrolled_with("threads-shape", false);
    open_work(&world, "eval", None);
    open_work(&world, "flaky-tests", Some("switchyard"));
    // A question to the owner in a piece of work.
    world
        .store
        .new_post_placed(
            &post(
                "switchyard",
                "owner",
                PostKind::Question,
                None,
                &question("Ship it?"),
            ),
            &[],
            &[],
            Some("eval"),
            None,
        )
        .unwrap();
    // The owner's thread in it, with a tag and a copy, a reply, a question
    // inside it and the owner's answer with words.
    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Run the eval on 3 repos.", "work": "eval", "tags": ["flywheel"], "cc": ["surveyor"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    reply(&world, "flywheel", note, "Started.");
    let asked = world
        .store
        .new_post(&post(
            "flywheel",
            "owner",
            PostKind::Question,
            Some(note),
            &question("Three or five?"),
        ))
        .unwrap()
        .id;
    ok(
        &world,
        &phone,
        &format!("/api/questions/{asked}/answer"),
        json!({"option": "A", "text": "Three for now."}),
    );
    // Two keyed threads in the stream between roles.
    placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        Some("test-a"),
        "test-a failed.",
    );
    placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        Some("test-b"),
        "test-b failed.",
    );
    // A Direct thread, closed and continued.
    let direct = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "A word?", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let yes = reply(&world, "flywheel", direct, "Yes.");
    // The owner's reply quotes flywheel's, chosen with the Reply control.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{direct}/reply"),
        json!({"text": "Good.", "reply_to": yes}),
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{direct}/close"),
        json!({"text": "Thanks."}),
    );
    // A post with a file, so the reads carry `files[]` and its fields.
    let chart = world
        .store
        .add_file(
            "chart.png",
            &crate::store::picture_samples::png(4, 3),
            "owner",
            &world.config.file_limits(),
        )
        .unwrap();
    let more = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "One more.", "to": "flywheel", "continues": direct, "files": [chart.id]}),
    )["topic"]
        .as_i64()
        .unwrap();
    // A reaction on it, so the reads carry `reactions[]` and its fields.
    world.store.react(more, "flywheel", "+1").unwrap();
    // Flywheel has it: the reads show its pick-up and its activity.
    world.store.pick_up("flywheel", &[more]).unwrap();
    // A role's note to the owner is an unread Direct thread.
    world
        .store
        .new_post(&post("surveyor", "owner", PostKind::Note, None, "Look."))
        .unwrap();
    // yardd's alert and a general thread the owner muted.
    world
        .store
        .new_post(&post(
            "yardd",
            "owner",
            PostKind::Alert,
            None,
            "Main is red.",
        ))
        .unwrap();
    let general = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Who owns docs?", "cc": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    ok(
        &world,
        &phone,
        &format!("/api/topics/{general}/mute"),
        json!({"muted": true}),
    );

    // A question with the design's card, answered by its button.
    let carded = super::writes::card_question(
        &world,
        "surveyor",
        &question("Schedule the window?"),
        &super::writes::example_card(),
    );
    ok(
        &world,
        &phone,
        &format!("/api/questions/{carded}/answer"),
        json!({"source": "go", "values": {"day": "2026-12-10", "hosts": ["box"], "note": "the review lane on t-231"}}),
    );

    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        any_role(paths_of([&nav])),
        any_role(paths_of([&fixture("nav.json")])),
        "nav"
    );

    let list = json_of(&world, "/api/topics?all=1&state=any");
    let mut theirs = paths_of([&fixture("threads.json")]);
    // The fixture's cursor for its own paging; the API does not return it.
    theirs.remove("topics.[].closed_post");
    assert_eq!(paths_of([&list]), theirs, "the thread list");

    // A permission request, so a thread with its card is among the reads.
    let activation =
        crate::store::journal_tests::running(&world.store, "flywheel", "topic:1", None);
    let crate::store::Asked::Waiting(request) = world
        .store
        .ask_permission(
            &crate::store::PermissionAsk {
                activation,
                tool: "Bash".to_string(),
                input: "git push origin v1.2".to_string(),
                removed: 1,
                reason: "The release needs the tag pushed.".to_string(),
                session: None,
                input_hash: "h".to_string(),
            },
            600_000,
            5,
        )
        .unwrap()
    else {
        panic!("over the limit");
    };
    let list = json_of(&world, "/api/topics?all=1&state=any");
    assert!(
        ids(&list).contains(&request.post.unwrap()),
        "the card's thread is listed"
    );

    let threads: Vec<Value> = ids(&list)
        .iter()
        .map(|id| json_of(&world, &format!("/api/topics/{id}")))
        .collect();
    // `reading[]` is empty until the ticket that builds it lands (D-118-1),
    // so its inner fields are the fixture's alone.
    let theirs: BTreeSet<String> = paths_of(&fixtures("threads"))
        .into_iter()
        .filter(|path| !path.starts_with("reading.[]."))
        .collect();
    assert_eq!(paths_of(&threads), theirs, "a thread");

    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(paths_of([&direct]), paths_of(&fixtures("direct")), "Direct");
}

#[test]
fn nav_counts_works_general_and_direct_and_states_the_system() {
    let (world, phone) = enrolled_with("threads-nav", false);
    open_work(&world, "eval", None);
    open_work(&world, "quiet", None);
    open_work(&world, "flaky-tests", Some("switchyard"));
    // eval: one thread the owner owes in, one where nobody but the owner owes.
    world
        .store
        .new_post_placed(
            &post(
                "surveyor",
                "owner",
                PostKind::Question,
                None,
                &question("Go?"),
            ),
            &[],
            &[],
            Some("eval"),
            None,
        )
        .unwrap();
    let mine = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Look at eval.", "work": "eval", "tags": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let thread = json_of(&world, &format!("/api/topics/{mine}"));
    assert_eq!(
        thread["to"], "flywheel",
        "a tag in a piece of work addresses the role"
    );
    assert_eq!(thread["work"], "eval");
    let nav = json_of(&world, "/api/nav");
    let eval = &nav["works"][0];
    assert_eq!(
        (&eval["slug"], &eval["open"], &eval["needs_you"]),
        (&json!("eval"), &json!(2), &json!(1))
    );
    assert_eq!(eval["waiting"], false, "flywheel owes in one");
    reply(&world, "flywheel", mine, "Looked.");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["works"][0]["waiting"], true);
    // A plain reply to the owner asks it nothing.
    assert_eq!(nav["works"][0]["needs_you"], 1);
    // A piece of work with no open thread is not waiting.
    assert_eq!(nav["works"][1]["slug"], "quiet");
    assert_eq!(
        (&nav["works"][1]["open"], &nav["works"][1]["waiting"]),
        (&json!(0), &json!(false))
    );
    // A stream's thread between roles counts in the stream, not in the
    // owner's lists.
    placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        Some("t1"),
        "t1 failed.",
    );
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["works"][2]["kind"], "stream");
    assert_eq!(nav["works"][2]["keeper"], "switchyard");
    assert_eq!(nav["works"][2]["open"], 1);
    assert_eq!(nav["needs_you"], 1);

    // General and Direct.
    let general = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Who owns docs?", "cc": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    assert_eq!(
        json_of(&world, &format!("/api/topics/{general}"))["to"],
        "surveyor",
        "triage"
    );
    // With nobody copied, a thread to triage is a conversation with it: Direct.
    let triaged = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Where does this go?"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let surveyor = json_of(&world, "/api/direct/surveyor");
    assert_eq!(surveyor["topics"][0]["id"], triaged);
    let direct = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Hi.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    // A tag of the owner makes it owe; a plain reply would not.
    let hello = NewPost {
        addressee: None,
        ..post("flywheel", "all", PostKind::Reply, Some(direct), "Hello.")
    };
    world
        .store
        .new_post_tagged(&hello, &["owner".to_string()], &[])
        .unwrap();
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        only(&nav["general"], &["open", "needs_you"]),
        json!({"open": 1, "needs_you": 0})
    );
    let rows: Vec<Value> = nav["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| only(row, &["role", "needs_you", "reading"]))
        .collect();
    assert_eq!(
        rows,
        [
            json!({"role": "surveyor", "needs_you": 0, "reading": false}),
            json!({"role": "flywheel", "needs_you": 1, "reading": false}),
            json!({"role": "switchyard", "needs_you": 0, "reading": false}),
        ]
    );
    assert_eq!(nav["needs_you"], 2);

    // The system dot: running, paused, then trouble for a condition and
    // for yardd's alert, which a role's alert does not make.
    assert_eq!(nav["system"]["state"], "running");
    assert_eq!(nav["merged_today"], 0);
    world.shared.lock().paused = true;
    assert_eq!(json_of(&world, "/api/nav")["system"]["state"], "paused");
    world.shared.lock().paused = false;
    world
        .store
        .new_post(&post(
            "flywheel",
            "owner",
            PostKind::Alert,
            None,
            "Lane stuck.",
        ))
        .unwrap();
    assert_eq!(json_of(&world, "/api/nav")["system"]["state"], "running");
    let alert = world
        .store
        .new_post(&post(
            "yardd",
            "owner",
            PostKind::Alert,
            None,
            "Main is red.",
        ))
        .unwrap()
        .id;
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["system"]["state"], "trouble");
    // Each alert root counts once.
    assert_eq!(nav["needs_you"], 4);
    let needs = json_of(&world, "/api/needs-you");
    assert!(needs["alerts"].as_array().unwrap().is_empty(), "{needs}");
    world.store.close_topic(alert, "owner", None).unwrap();
    assert_eq!(json_of(&world, "/api/nav")["system"]["state"], "running");
    world
        .store
        .condition_set("worker:far-host", &[], Some("down"))
        .unwrap();
    assert_eq!(json_of(&world, "/api/nav")["system"]["state"], "trouble");

    let t = super::tickets::ticket(&world, "example/yard", "Merged", "", None);
    world
        .store
        .append_event(t, "merge.done", &json!({}))
        .unwrap();
    assert_eq!(json_of(&world, "/api/nav")["merged_today"], 1);
}

#[test]
fn the_list_queries_select_by_work_general_needs_and_all() {
    let (world, phone) = enrolled_with("threads-queries", false);
    open_work(&world, "eval", None);
    open_work(&world, "flaky-tests", Some("switchyard"));
    let in_eval = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Eval?", "work": "eval"}),
    )["topic"]
        .as_i64()
        .unwrap();
    // With no role named it goes to triage; a copy makes it more than a
    // conversation with the triage role, so it is General, not Direct.
    let general = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Docs?", "cc": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let direct = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Hi.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let asked = world
        .store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            None,
            &question("Go?"),
        ))
        .unwrap()
        .id;
    let keyed = placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        Some("t1"),
        "t1 failed.",
    );
    let between = world
        .store
        .new_post(&post(
            "surveyor",
            "flywheel",
            PostKind::Note,
            None,
            "Between us.",
        ))
        .unwrap()
        .id;

    let list = |query: &str| ids(&json_of(&world, &format!("/api/topics?{query}")));
    assert_eq!(list(""), [in_eval, general, direct, asked]);
    assert_eq!(list("work=eval"), [in_eval]);
    // A stream lists its threads in full, the owner a member or not.
    assert_eq!(list("work=flaky-tests"), [keyed]);
    // A question from one role with no piece of work is Direct with it.
    assert_eq!(list("general=1"), [general]);
    assert_eq!(list("needs=1"), [asked]);
    assert_eq!(
        list("all=1"),
        [in_eval, general, direct, asked, keyed, between]
    );
    assert_eq!(list("role=flywheel"), [general, direct]);

    // A thread the owner is no member of is readable.
    let read = json_of(&world, &format!("/api/topics/{between}"));
    assert_eq!(read["members"], json!(["flywheel", "surveyor"]));
    assert_eq!(read["reading"], json!([]));
    assert_eq!(
        read["summary"],
        json!({"text": null, "upto": null, "at": null, "pending": false, "error": null})
    );
    assert_eq!(
        json_of(&world, &format!("/api/topics/{keyed}"))["sightings_7d"],
        1
    );

    // Muted: listed with `muted`, in no count until the owner owes.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{general}/mute"),
        json!({"muted": true}),
    );
    let muted = &json_of(&world, "/api/topics?general=1")["topics"][0];
    assert_eq!(
        (&muted["id"], &muted["muted"]),
        (&json!(general), &json!(true))
    );
    let general_row = json_of(&world, "/api/nav")["general"].clone();
    assert_eq!(
        (
            &general_row["open"],
            &general_row["needs_you"],
            &general_row["unread"]
        ),
        (&json!(0), &json!(0), &json!(0))
    );
    // In a thread of three a reply owes nobody unless it tags.
    world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                ..post(
                    "surveyor",
                    "all",
                    PostKind::Reply,
                    Some(general),
                    "Design does.",
                )
            },
            &["owner".to_string()],
            &[],
        )
        .unwrap();
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        only(&nav["general"], &["open", "needs_you"]),
        json!({"open": 1, "needs_you": 1})
    );
    assert_eq!(nav["needs_you"], 2);
    // The clock stands still, so the order is by id.
    assert_eq!(list("needs=1"), [general, asked]);
    // Muting a thread the owner is no member of makes the owner one.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{between}/mute"),
        json!({"muted": true}),
    );
    assert!(list("").contains(&between));
    ok(
        &world,
        &phone,
        &format!("/api/topics/{general}/mute"),
        json!({"muted": false}),
    );
    assert_eq!(
        json_of(&world, &format!("/api/topics/{general}"))["muted"],
        false
    );
    refused(
        &world,
        &phone,
        "/api/topics/999/mute",
        json!({"muted": true}),
        "404",
    );
    refused(
        &world,
        &phone,
        &format!("/api/topics/{general}/mute"),
        json!({}),
        "400",
    );
}

#[test]
fn state_any_pages_open_and_closed_together_by_the_last_post() {
    let (world, phone) = enrolled_with("threads-any", false);
    let mut made = Vec::new();
    for n in 0..25 {
        let id = ok(
            &world,
            &phone,
            "/api/topics",
            json!({"text": format!("Thread {n}.")}),
        )["topic"]
            .as_i64()
            .unwrap();
        if n % 2 == 0 {
            ok(
                &world,
                &phone,
                &format!("/api/topics/{id}/close"),
                json!({"text": ""}),
            );
        }
        made.push(id);
    }
    let first = json_of(&world, "/api/topics?state=any");
    let page: Vec<i64> = ids(&first);
    assert_eq!(page.len(), 20);
    let lasts: Vec<i64> = first["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| topic["last_id"].as_i64().unwrap())
        .collect();
    assert!(lasts.windows(2).all(|pair| pair[0] > pair[1]), "{lasts:?}");
    assert_eq!(first["next_before"], lasts[19]);
    let rest = json_of(
        &world,
        &format!("/api/topics?state=any&before={}", lasts[19]),
    );
    assert_eq!(ids(&rest).len(), 5);
    assert_eq!(rest["next_before"], Value::Null);
    let mut seen: Vec<i64> = page.into_iter().chain(ids(&rest)).collect();
    seen.sort_unstable();
    assert_eq!(seen, made);
    assert_eq!(status(&get(world.addr, "/api/topics?state=some")), "400");
}

#[test]
fn direct_reads_the_owners_threads_with_a_role_as_rows_30_to_a_page_in_started_order() {
    let (world, phone) = enrolled_with("threads-direct", false);
    open_work(&world, "eval", None);
    let mut started = Vec::new();
    for n in 0..32 {
        let id = ok(
            &world,
            &phone,
            "/api/topics",
            json!({"text": format!("Thread {n}."), "to": "flywheel"}),
        )["topic"]
            .as_i64()
            .unwrap();
        started.push(id);
    }
    // The first is closed: a role's page holds done threads too.
    reply(&world, "flywheel", started[0], "Yes.");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{}/close", started[0]),
        json!({"text": "Done."}),
    );
    // Not Direct: in a piece of work, or with a third member.
    ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Eval.", "work": "eval", "tags": ["flywheel"]}),
    );
    ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Three.", "to": "flywheel", "cc": ["surveyor"]}),
    );

    let page = json_of(&world, "/api/direct/flywheel");
    assert_eq!(page["role"], "flywheel");
    let rows = ids(&page);
    assert_eq!(rows, started[2..].to_vec(), "the newest 30, oldest first");
    assert_eq!(page["next_before"], started[2]);
    assert_eq!(page["topics"][29]["title"], "Thread 31.");
    let older = json_of(
        &world,
        &format!("/api/direct/flywheel?before={}", started[2]),
    );
    assert_eq!(ids(&older), started[..2].to_vec());
    assert_eq!(older["next_before"], Value::Null);
    assert_eq!(
        (
            &older["topics"][0]["state"],
            &older["topics"][0]["repliers"]
        ),
        (&json!("closed"), &json!(["flywheel"]))
    );
    assert_eq!(
        json_of(&world, "/api/direct/switchyard")["topics"],
        json!([])
    );
    assert_eq!(status(&get(world.addr, "/api/direct/nobody")), "404");
    assert_eq!(
        status(&get(world.addr, "/api/direct/flywheel?before=x")),
        "400"
    );
}

/// The rows a channel and a role's page draw: the root's text cut at 600
/// bytes, the roles that replied, and `order=started` paged by `before`.
#[test]
fn rows_carry_the_root_text_and_repliers_and_order_started_pages_by_before() {
    let (world, phone) = enrolled_with("threads-started", false);
    open_work(&world, "eval", None);
    let long = "é".repeat(400);
    let first = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": long, "work": "eval", "tags": ["flywheel", "surveyor", "switchyard"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    for sender in ["flywheel", "surveyor", "switchyard", "flywheel"] {
        reply(&world, sender, first, "Seen.");
    }
    let mut ids_made = vec![first];
    for n in 1..33 {
        let id = ok(
            &world,
            &phone,
            "/api/topics",
            json!({"text": format!("Short {n}."), "work": "eval"}),
        )["topic"]
            .as_i64()
            .unwrap();
        ids_made.push(id);
    }
    let page = json_of(&world, "/api/topics?work=eval&state=any&order=started");
    assert_eq!(ids(&page), ids_made[3..].to_vec());
    assert_eq!(page["next_before"], ids_made[3]);
    let older = json_of(
        &world,
        &format!(
            "/api/topics?work=eval&state=any&order=started&before={}",
            ids_made[3]
        ),
    );
    assert_eq!(ids(&older), ids_made[..3].to_vec());
    assert_eq!(older["next_before"], Value::Null);
    let row = &older["topics"][0];
    let text = row["root_text"].as_str().unwrap();
    // 600 bytes is 300 two-byte characters.
    assert_eq!((text.len(), text.chars().count()), (600, 300));
    assert_eq!(row["root_more"], true);
    assert_eq!(
        row["repliers"],
        json!(["flywheel", "switchyard", "surveyor"])
    );
    let short = &page["topics"][0];
    assert_eq!(
        (&short["root_text"], &short["root_more"], &short["repliers"]),
        (&json!("Short 3."), &json!(false), &json!([]))
    );
    assert_eq!(status(&get(world.addr, "/api/topics?order=newest")), "400");
}

/// Started order is the order roots were made, by root id, the same as the
/// page's cursor: a clock that steps back between two threads does not
/// reorder them, skip one or repeat one across pages.
#[test]
fn order_started_follows_creation_when_the_clock_steps_back() {
    let (world, phone) = enrolled_with("threads-started-clock", false);
    open_work(&world, "eval", None);
    let make = |text: &str| {
        ok(
            &world,
            &phone,
            "/api/topics",
            json!({"text": text, "work": "eval"}),
        )["topic"]
            .as_i64()
            .unwrap()
    };
    let older = make("First.");
    let at = json_of(&world, &format!("/api/topics/{older}"))["at"]
        .as_i64()
        .unwrap();
    world.clock.step(crate::types::Timestamp(at - 3_600_000));
    let newer = make("Second.");
    let page = json_of(&world, "/api/topics?work=eval&state=any&order=started");
    assert_eq!(ids(&page), [older, newer]);
    assert!(page["topics"][1]["at"].as_i64().unwrap() < page["topics"][0]["at"].as_i64().unwrap());
}

/// Unread follows the owner's last look, kept by the server: a role's post
/// after it makes the thread unread, the owner's own does not, and the
/// look only moves forward.
#[test]
fn unread_follows_the_owners_last_look_and_ignores_the_owners_own_posts() {
    let (world, phone) = enrolled_with("threads-unread", false);
    open_work(&world, "eval", None);
    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Run it.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let row = |world: &World| json_of(world, "/api/direct/flywheel")["topics"][0].clone();
    let nav_unread = |world: &World| {
        json_of(world, "/api/nav")["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == "flywheel")
            .unwrap()["unread"]
            .clone()
    };
    // A new thread holding only the owner's own post is read, with no
    // `reads` row (D-214-4).
    assert_eq!(row(&world)["unread"], false);
    assert_eq!(nav_unread(&world), 0);
    let answer = reply(&world, "flywheel", note, "On it.");
    assert_eq!(row(&world)["unread"], true);
    assert_eq!(nav_unread(&world), 1);
    assert_eq!(
        json_of(&world, &format!("/api/topics/{note}"))["unread"],
        true
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/seen"),
        json!({"post": answer}),
    );
    assert_eq!(row(&world)["unread"], false);
    assert_eq!(nav_unread(&world), 0);
    // A lower id is accepted and changes nothing.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/seen"),
        json!({"post": note}),
    );
    assert_eq!(row(&world)["unread"], false);
    // The owner's reply after the look leaves it read.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/reply"),
        json!({"text": "Thanks."}),
    );
    assert_eq!(row(&world)["unread"], false);
    // A role's next post makes it unread again; muting hides it.
    reply(&world, "flywheel", note, "Done.");
    assert_eq!(row(&world)["unread"], true);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/mute"),
        json!({"muted": true}),
    );
    assert_eq!(row(&world)["unread"], false);
    assert_eq!(nav_unread(&world), 0);

    // A channel's count and its latest post.
    let eval = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Eval?", "work": "eval", "tags": ["surveyor"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    assert_eq!(json_of(&world, "/api/nav")["works"][0]["unread"], 0);
    let late = reply(&world, "surveyor", eval, "Yes.");
    let nav = json_of(&world, "/api/nav");
    let work = &nav["works"][0];
    assert_eq!(
        (&work["slug"], &work["unread"]),
        (&json!("eval"), &json!(1))
    );
    let at = world.store.post(late).unwrap().at.0;
    assert_eq!(work["last_at"], at);
    assert_eq!(nav["general"]["last_at"], Value::Null);

    // A post in another thread, a post that is no post and a stranger's
    // write are refused.
    refused(
        &world,
        &phone,
        &format!("/api/topics/{note}/seen"),
        json!({"post": late}),
        "400",
    );
    refused(
        &world,
        &phone,
        "/api/topics/9999/seen",
        json!({"post": 9999}),
        "404",
    );
    let stranger = request(
        world.addr,
        None,
        "POST",
        &format!("/api/topics/{eval}/seen"),
        &json!({"post": late}).to_string(),
        None,
    );
    assert_eq!(status(&stranger), "401");
}

/// Nav carries every role's mark, the same on every read, and a picked
/// one once set; needs-you names who asked.
#[test]
fn nav_carries_each_roles_mark_and_needs_you_names_who_asked() {
    let (world, phone) = enrolled_with("threads-marks", false);
    let first = json_of(&world, "/api/nav");
    assert_eq!(json_of(&world, "/api/nav")["roles"], first["roles"]);
    let marks = &first["roles"];
    let flywheel = &marks["flywheel"]["mark"];
    assert!(flywheel["glyph"].is_string() && flywheel["colour"].is_string());
    let direct = first["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["role"] == "flywheel")
        .unwrap();
    assert_eq!(&direct["mark"], flywheel);
    assert_eq!(direct["activity"], Value::Null);
    world
        .store
        .set_mark(
            &world.config.role_names(),
            "flywheel",
            Some("star"),
            Some("teal"),
            "flywheel",
        )
        .unwrap();
    assert_eq!(
        json_of(&world, "/api/nav")["roles"]["flywheel"]["mark"],
        json!({"glyph": "star", "colour": "teal"})
    );

    // A question to the owner, then a role's tag of the owner in the
    // same thread: the older one has waited longest.
    let asked = world
        .store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            None,
            &question("Ship it?"),
        ))
        .unwrap()
        .id;
    let _ = phone;
    // Flywheel joins by the surveyor's tag, then tags the owner: a second
    // debt, newer than the question.
    world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                ..post("surveyor", "all", PostKind::Reply, Some(asked), "Flywheel?")
            },
            &["flywheel".to_string()],
            &[],
        )
        .unwrap();
    let newer = world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Reply, Some(asked), "Me too.")
            },
            &["owner".to_string()],
            &[],
        )
        .unwrap()
        .id;
    assert!(newer > asked);
    world
        .store
        .new_post(&post(
            "yardd",
            "owner",
            PostKind::Alert,
            None,
            "Main is red.",
        ))
        .unwrap();
    let needs = json_of(&world, "/api/needs-you");
    let by: Vec<(i64, String)> = needs["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_i64().unwrap(),
                row["asked_by"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(by.contains(&(asked, "surveyor".to_string())), "{by:?}");
    assert!(by.iter().any(|(_, who)| who == "yardd"), "{by:?}");

    // A role that picked up the owner's post in a Direct thread has it.
    let flywheel_row = |world: &World| {
        json_of(world, "/api/nav")["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == "flywheel")
            .unwrap()["activity"]
            .clone()
    };
    assert_eq!(flywheel_row(&world), Value::Null);
    let ask = world
        .store
        .new_post(&post("owner", "flywheel", PostKind::Note, None, "Look."))
        .unwrap()
        .id;
    world.store.pick_up("flywheel", &[ask]).unwrap();
    assert_eq!(flywheel_row(&world), json!("has_it"));
}

/// The asker is read with the thread's reopen event: a tag from before the
/// close is settled, so the owner's debt is the later tagger's.
#[test]
fn asked_by_ignores_what_a_close_and_reopen_settled() {
    let (world, _phone) = enrolled_with("threads-asked-reopen", false);
    let tag = ["owner".to_string()];
    let root = world
        .store
        .new_post_tagged(
            &post(
                "surveyor",
                "flywheel",
                PostKind::Note,
                None,
                "Look at this.",
            ),
            &tag,
            &[],
        )
        .unwrap()
        .id;
    reply(&world, "flywheel", root, "Looking.");
    world.store.close_topic(root, "surveyor", None).unwrap();
    world.store.reopen_topic(root, "owner", None).unwrap();
    let asked = |world: &World| {
        json_of(world, "/api/needs-you")["topics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == root)
            .map(|row| row["asked_by"].clone())
    };
    // The reopen settled Surveyor's tag: the owner owes nothing yet.
    assert_eq!(asked(&world), None);
    world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                ..post(
                    "flywheel",
                    "all",
                    PostKind::Reply,
                    Some(root),
                    "Over to you.",
                )
            },
            &tag,
            &[],
        )
        .unwrap();
    assert_eq!(asked(&world), Some(json!("flywheel")));
}

#[test]
fn starting_a_thread_refuses_what_its_row_refuses_and_continues_both_ways() {
    let (world, phone) = enrolled_with("threads-open", false);
    open_work(&world, "eval", None);
    let open = "/api/topics";
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "to": "flywheel", "work": "eval"}),
        "400",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "to": "nobody"}),
        "400",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "work": "nowhere"}),
        "404",
    );
    refused(&world, &phone, open, json!({"text": "  "}), "400");
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "colour": "red"}),
        "400",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "tags": ["nobody"]}),
        "400",
    );

    let first = ok(
        &world,
        &phone,
        open,
        json!({"text": "First.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Again.", "continues": first}),
        "409",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Again.", "continues": 999}),
        "404",
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{first}/close"),
        json!({"text": ""}),
    );
    let next = ok(
        &world,
        &phone,
        open,
        json!({"text": "Again.", "continues": first}),
    )["topic"]
        .as_i64()
        .unwrap();
    let new = json_of(&world, &format!("/api/topics/{next}"));
    assert_eq!(new["continues"], json!({"id": first, "title": "First."}));
    assert_eq!(new["posts"][0]["reply_to"], first);
    let old = json_of(&world, &format!("/api/topics/{first}"));
    assert_eq!(
        old["continued_in"],
        json!([{"id": next, "title": "Again."}])
    );
    let event = old["posts"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&event["kind"], &event["sender"]),
        (&json!("event"), &json!("yardd"))
    );
    assert_eq!(event["text"], format!("Continues in #{next}"));
    assert_eq!(old["state"], "closed", "the event leaves it closed");
    // Any post of the closed topic names it.
    let close = old["posts"][1]["id"].as_i64().unwrap();
    let third = ok(
        &world,
        &phone,
        open,
        json!({"text": "Third.", "continues": close}),
    )["topic"]
        .as_i64()
        .unwrap();
    assert_eq!(
        json_of(&world, &format!("/api/topics/{third}"))["continues"]["id"],
        first
    );

    // A reply quoting a post of its thread, with a tag; one quoting a post
    // elsewhere is refused.
    let quoted = reply(&world, "surveyor", next, "On it.");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{next}/reply"),
        json!({"text": "Thanks.", "reply_to": quoted, "tags": ["flywheel"]}),
    );
    let read = json_of(&world, &format!("/api/topics/{next}"));
    // The tag writes an event after the reply.
    let last = read["posts"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|post| post["kind"] == "reply")
        .unwrap();
    assert_eq!(
        (&last["sender"], &last["reply_to"], &last["tags"]),
        (&json!("owner"), &json!(quoted), &json!(["flywheel"]))
    );
    refused(
        &world,
        &phone,
        &format!("/api/topics/{next}/reply"),
        json!({"text": "Hm.", "reply_to": first}),
        "400",
    );
}

#[test]
fn the_owners_reply_quotes_only_what_reply_to_names_and_each_read_post_carries_its_quote() {
    let (world, phone) = enrolled_with("threads-quote", false);
    // A Direct thread with flywheel: its posts are read with GET /api/topics/{id}.
    let root = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Where is the queue?", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let theirs = reply(&world, "flywheel", root, "The box.");
    let quoting = |text: &str, reply_to: Option<i64>| {
        let mut body = json!({"text": text});
        if let Some(id) = reply_to {
            body["reply_to"] = json!(id);
        }
        ok(&world, &phone, &format!("/api/topics/{root}/reply"), body)["post"]
            .as_i64()
            .unwrap()
    };
    let long = format!("{}\nThe rest.", "é".repeat(80));
    let chosen = quoting(&long, Some(theirs));
    let plain = quoting("And when?", None);
    // A role quotes with `yard post --quote`; here through the store, as the
    // command does.
    let role_post = world
        .store
        .joined(|| -> Result<_, crate::store::StoreError> {
            let post = world.store.new_post(&NewPost {
                addressee: None,
                ..post(
                    "flywheel",
                    "all",
                    PostKind::Reply,
                    Some(plain),
                    "The box, today.",
                )
            })?;
            world.store.quote_post(&post, chosen)?;
            Ok(post.id)
        })
        .unwrap();

    let read = json_of(&world, &format!("/api/topics/{root}"));
    let of = |id: i64| {
        read["posts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|post| post["id"] == id)
            .unwrap()["quote"]
            .clone()
    };
    assert_eq!(
        of(chosen),
        json!({"id": theirs, "sender": "flywheel", "line": "The box."})
    );
    assert_eq!(of(plain), Value::Null, "no reply_to, no quote");
    // The owner's post has no headline: its first line, cut at 140 bytes on
    // a character boundary.
    let line = "é".repeat(70);
    assert_eq!(line.len(), 140);
    assert_eq!(
        of(role_post),
        json!({"id": chosen, "sender": "owner", "line": line})
    );
    assert_eq!(of(root), Value::Null);
    assert_eq!(of(theirs), Value::Null);
}

#[test]
fn place_moves_a_thread_and_refuses_what_its_row_refuses() {
    let (world, phone) = enrolled_with("threads-place", false);
    open_work(&world, "eval", None);
    let id = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Where?", "cc": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let place = format!("/api/topics/{id}/place");
    refused(&world, &phone, &place, json!({}), "400");
    refused(
        &world,
        &phone,
        &place,
        json!({"work": "eval", "general": true}),
        "400",
    );
    refused(&world, &phone, &place, json!({"work": "nowhere"}), "404");
    refused(
        &world,
        &phone,
        "/api/topics/999/place",
        json!({"work": "eval"}),
        "404",
    );
    ok(&world, &phone, &place, json!({"work": "eval"}));
    assert_eq!(ids(&json_of(&world, "/api/topics?work=eval")), [id]);
    refused(&world, &phone, &place, json!({"work": "eval"}), "409");
    ok(&world, &phone, &place, json!({"general": true}));
    assert_eq!(ids(&json_of(&world, "/api/topics?general=1")), [id]);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/close"),
        json!({"text": ""}),
    );
    refused(&world, &phone, &place, json!({"work": "eval"}), "409");
}

#[test]
fn a_thread_started_with_no_role_is_triaged_and_is_trouble_after_an_hour_until_placed() {
    let (world, phone) = enrolled_with("threads-triage", false);
    let start = |body: Value| {
        ok(&world, &phone, "/api/topics", body)["topic"]
            .as_i64()
            .unwrap()
    };
    let id = start(json!({"text": "Where does this go?"}));
    let tagged = start(json!({"text": "Ask flywheel", "tags": ["flywheel"]}));
    let direct = start(json!({"text": "Just you", "to": "flywheel"}));
    assert!(world.store.is_triage_note(id).unwrap());
    assert!(!world.store.is_triage_note(direct).unwrap());
    let at = world.store.post(id).unwrap().at.0;
    world.clock.advance(std::time::Duration::from_secs(3600));
    let untriaged = |trouble: &Value| -> Vec<Value> {
        trouble
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["kind"] == "untriaged")
            .cloned()
            .collect()
    };
    let trouble = json_of(&world, "/api/system")["trouble"].clone();
    let expected =
        json!({"kind": "untriaged", "role": "surveyor", "count": 1, "since": at, "topic": id});
    assert_eq!(untriaged(&trouble)[0], expected, "{trouble}");
    assert!(
        untriaged(&trouble).iter().all(|t| t["topic"] != tagged),
        "{trouble}"
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/place"),
        json!({"general": true}),
    );
    let trouble = json_of(&world, "/api/system")["trouble"].clone();
    assert!(
        untriaged(&trouble).iter().all(|t| t["topic"] != id),
        "{trouble}"
    );
}

#[test]
fn works_opens_a_piece_of_work_in_a_session_and_a_stream_with_its_challenge() {
    let (world, phone) = enrolled_with("threads-works", false);
    let works = "/api/works";
    let value = ok(
        &world,
        &phone,
        works,
        json!({"name": "Fiber Cutover!", "scope": "Moving fiber."}),
    );
    assert_eq!(value["slug"], "fiber-cutover");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        (&nav["works"][0]["name"], &nav["works"][0]["kind"]),
        (&json!("Fiber Cutover!"), &json!("work"))
    );
    refused(
        &world,
        &phone,
        works,
        json!({"name": "fiber cutover", "scope": "Again."}),
        "409",
    );
    let long = "x".repeat(141);
    for bad in [
        json!({"name": " ", "scope": "Blank name."}),
        json!({"name": "Docs", "scope": ""}),
        json!({"name": long, "scope": "Too long."}),
        json!({"name": "Docs", "scope": "Two\nlines."}),
        json!({"name": "Docs", "scope": "A keeper.", "keeper": "surveyor"}),
    ] {
        refused(&world, &phone, works, bad, "400");
    }
    // A stream's body is checked once its challenge is through.
    for bad in [
        json!({"name": "Docs", "scope": "No keeper.", "stream": true}),
        json!({"name": "Docs", "scope": "Odd keeper.", "stream": true, "keeper": "nobody"}),
    ] {
        let (code, value) = pressed(&world, &phone, works, &bad.to_string());
        assert_eq!(code, "400", "{bad}: {value}");
    }
    // A stream is an action: refused without its challenge, then opened.
    let stream = json!({"name": "Flaky tests", "scope": "One per test.", "stream": true, "keeper": "switchyard"}).to_string();
    let answer = request(
        world.addr,
        Some(&phone.session),
        "POST",
        works,
        &stream,
        None,
    );
    assert_eq!(status(&answer), "401", "{answer}");
    let error: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(error["error"], "challenge_required");
    let (code, value) = pressed(&world, &phone, works, &stream);
    assert_eq!(code, "200", "{value}");
    let nav = json_of(&world, "/api/nav");
    assert_eq!(
        (&nav["works"][1]["slug"], &nav["works"][1]["keeper"]),
        (&json!("flaky-tests"), &json!("switchyard"))
    );
}

#[test]
fn with_signed_writes_on_a_stream_needs_an_assertion_and_the_session_writes_do_not() {
    let (world, phone) = enrolled_with("threads-signed", true);
    let stream = json!({"name": "Flaky tests", "scope": "One per test.", "stream": true, "keeper": "switchyard"});
    let (code, value) = write(&world, &phone, "/api/works", &stream);
    assert_eq!(
        (code.as_str(), &value["error"]),
        ("401", &json!("assertion_required")),
        "{value}"
    );
    ok(
        &world,
        &phone,
        "/api/works",
        json!({"name": "Eval", "scope": "The eval."}),
    );
    let id = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Go.", "work": "eval"}),
    )["topic"]
        .as_i64()
        .unwrap();
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/place"),
        json!({"general": true}),
    );
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/mute"),
        json!({"muted": true}),
    );
    // Without a session nothing is written.
    let answer = request(
        world.addr,
        None,
        "POST",
        "/api/topics",
        r#"{"text": "Hi."}"#,
        None,
    );
    assert_eq!(status(&answer), "401");
}

#[test]
fn an_answer_stores_the_owners_words_after_the_option() {
    let (world, phone) = enrolled_with("threads-answer", false);
    let asked = world
        .store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            None,
            &question("Go?"),
        ))
        .unwrap()
        .id;
    ok(
        &world,
        &phone,
        &format!("/api/questions/{asked}/answer"),
        json!({"option": "A", "text": "But slowly."}),
    );
    let read = json_of(&world, &format!("/api/topics/{asked}"));
    let answer = read["posts"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&answer["kind"], &answer["text"]),
        (&json!("answer"), &json!("A. Yes\n\nBut slowly."))
    );
    assert_eq!(read["posts"][0]["answered"], answer["id"]);
    assert_eq!(read["state"], "closed");
}

#[test]
fn work_and_all_combine_and_a_non_stream_work_lists_only_the_owners_threads_without_all() {
    let (world, phone) = enrolled_with("threads-work-all", false);
    open_work(&world, "eval", None);
    open_work(&world, "flaky-tests", Some("switchyard"));
    let mine = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Eval?", "work": "eval"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let elsewhere = ok(&world, &phone, "/api/topics", json!({"text": "Docs?"}))["topic"]
        .as_i64()
        .unwrap();
    let between = world
        .store
        .new_post(&post(
            "surveyor",
            "flywheel",
            PostKind::Note,
            None,
            "Between us.",
        ))
        .unwrap()
        .id;
    world
        .store
        .place_topic(between, Some("eval"), "surveyor")
        .unwrap();
    let in_stream = placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        None,
        "Flaky.",
    );

    let list = |query: &str| ids(&json_of(&world, &format!("/api/topics?{query}")));
    // An ordinary piece of work lists what the owner takes part in.
    assert_eq!(list("work=eval"), [mine]);
    // `all` widens the membership and keeps the work.
    assert_eq!(list("work=eval&all=1"), [mine, between]);
    assert!(!list("work=eval&all=1").contains(&elsewhere));
    // A stream lists its threads in full without it.
    assert_eq!(list("work=flaky-tests"), [in_stream]);
}

#[test]
fn a_summary_counts_no_event_and_sightings_count_a_keyed_thread_s_role_posts_in_7_days() {
    let (world, phone) = enrolled_with("threads-events", false);
    open_work(&world, "flaky-tests", Some("switchyard"));
    let keyed = placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        Some("t1"),
        "t1 failed.",
    );
    let unkeyed = placed(
        &world,
        "switchyard",
        "flywheel",
        "flaky-tests",
        None,
        "Something failed.",
    );
    reply(&world, "switchyard", keyed, "Seen again.");
    // The owner's reply is no sighting.
    reply(&world, "owner", keyed, "Look again.");
    let seen = |id: i64| json_of(&world, &format!("/api/topics/{id}"))["sightings_7d"].clone();
    let in_list = |id: i64| {
        json_of(&world, "/api/topics?work=flaky-tests")["topics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|topic| topic["id"] == json!(id))
            .unwrap()["sightings_7d"]
            .clone()
    };
    assert_eq!((seen(keyed), in_list(keyed)), (json!(2), json!(2)));
    // A stream's thread without a key counts none.
    assert_eq!(seen(unkeyed), Value::Null);
    // The owner's keyed root is no sighting: with no role post it counts
    // none, and with one role reply it counts that reply alone.
    let owned = placed(
        &world,
        "owner",
        "switchyard",
        "flaky-tests",
        Some("t2"),
        "Check t2.",
    );
    assert_eq!((seen(owned), in_list(owned)), (json!(0), json!(0)));
    reply(&world, "switchyard", owned, "t2 failed.");
    assert_eq!((seen(owned), in_list(owned)), (json!(1), json!(1)));

    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Docs?", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let answer = reply(&world, "flywheel", note, "Which?");
    world
        .store
        .new_post_tagged(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Reply, Some(note), "Ask them.")
            },
            &["surveyor".to_string()],
            &[],
        )
        .unwrap();
    let read = json_of(&world, &format!("/api/topics/{note}"));
    assert_eq!(
        read["posts"].as_array().unwrap().last().unwrap()["kind"],
        "event"
    );
    // A thread outside a stream counts none.
    assert_eq!(read["sightings_7d"], Value::Null);
    assert_eq!(
        (&read["replies"], &read["last_from"]),
        (&json!(2), &json!("flywheel"))
    );
    assert_ne!(read["last_id"], json!(answer));
    let listed = &json_of(&world, "/api/topics?state=any")["topics"];
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(note))
        .unwrap();
    assert_eq!(
        (&row["replies"], &row["last_from"]),
        (&json!(2), &json!("flywheel"))
    );

    // 8 days on, the root and the first reply are out of the window.
    world
        .clock
        .advance(std::time::Duration::from_secs(8 * 24 * 3600));
    reply(&world, "flywheel", keyed, "Seen a third time.");
    assert_eq!((seen(keyed), in_list(keyed)), (json!(1), json!(1)));
}

#[test]
fn a_muted_note_sends_no_alert_though_a_role_has_owed_a_reply_for_an_hour() {
    let (world, phone) = enrolled_with("threads-mute-alert", false);
    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Status?", "to": "switchyard"}),
    )["topic"]
        .as_i64()
        .unwrap();
    world
        .clock
        .advance(std::time::Duration::from_secs(2 * 3600));
    let notes = || {
        json_of(&world, "/api/needs-you")["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|alert| alert["topic"] == json!(note))
            .count()
    };
    assert_eq!(notes(), 1);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/mute"),
        json!({"muted": true}),
    );
    assert_eq!(notes(), 0);
}

#[test]
fn works_refuses_a_field_the_trim_would_have_let_through() {
    let (world, phone) = enrolled_with("threads-works-trim", false);
    let long = format!(" {} ", "x".repeat(140));
    for bad in [
        json!({"name": "Docs", "scope": "\nOne line"}),
        json!({"name": "Docs", "scope": "One line\n"}),
        json!({"name": "\nDocs", "scope": "A scope."}),
        json!({"name": "Docs", "scope": long}),
        json!({"name": long, "scope": "A scope."}),
    ] {
        refused(&world, &phone, "/api/works", bad, "400");
    }
}

/// A thread from flywheel to the owner: its root's id.
fn thread(world: &World, body: &str) -> i64 {
    let new = post("flywheel", "owner", PostKind::Note, None, body);
    world.store.new_post(&new).unwrap().id
}

#[test]
fn two_presses_at_once_share_one_summary_job() {
    let (world, phone) = enrolled_with("summary-shared", false);
    let topic = thread(&world, "Where does the cap stand?");
    reply(&world, "owner", topic, "Daily, I think.");
    let path = format!("/api/topics/{topic}/summary");
    let presses: Vec<_> = (0..2)
        .map(|_| {
            let (addr, session, path) = (world.addr, phone.session.clone(), path.clone());
            std::thread::spawn(move || {
                let answer = request(addr, Some(&session), "POST", &path, "{}", None);
                (status(&answer).to_string(), body(&answer).to_string())
            })
        })
        .collect();
    let mut jobs = Vec::new();
    for press in presses {
        let (code, reply) = press.join().unwrap();
        assert_eq!(code, "200", "{reply}");
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["summary"]["pending"], true, "{reply}");
        assert_eq!(reply["summary"]["text"], Value::Null);
        jobs.push(reply["job"].as_i64().unwrap());
    }
    assert_eq!(jobs[0], jobs[1]);
    assert_eq!(world.store.live_summary_jobs().unwrap().len(), 1);
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    assert_eq!(read["summary"]["pending"], true);
}

#[test]
fn a_press_over_the_days_cap_answers_429_while_the_first_job_runs() {
    let (world, phone) = enrolled_with("summary-cap", false);
    let limits = world.config.summary_limits();
    // Spend all but two reserves of the day on another thread.
    let filler = thread(&world, "Filler");
    for _ in 0..(limits.per_day / limits.reserve - 2) {
        let Pressed::Started(view) = world.store.press_summary(filler, limits).unwrap() else {
            panic!("the filler press started nothing");
        };
        let failed = SummaryEnd::Failed("spent".into());
        world
            .store
            .end_summary_job(view.pending.unwrap(), &failed, Some(limits.reserve))
            .unwrap();
    }
    let first = thread(&world, "First");
    let second = thread(&world, "Second");
    let third = thread(&world, "Third");
    // One reserve left after the first press: the second takes it.
    let started = ok(
        &world,
        &phone,
        &format!("/api/topics/{first}/summary"),
        json!({}),
    );
    let jobs = FakeJobRunner::new();
    jobs.hold(true);
    crate::summaries::tick(&world.store, &world.config, &jobs).unwrap();
    assert_eq!(jobs.started().len(), 1);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{second}/summary"),
        json!({}),
    );
    let (code, value) = write(
        &world,
        &phone,
        &format!("/api/topics/{third}/summary"),
        &json!({}),
    );
    assert_eq!(code, "429", "{value}");
    assert_eq!(value["error"], "summary_cap");
    assert!(value["detail"].as_str().unwrap().contains("00:00 UTC"));
    // The first job still runs; pressing again joins it.
    let joined = ok(
        &world,
        &phone,
        &format!("/api/topics/{first}/summary"),
        json!({}),
    );
    assert_eq!(joined["job"], started["job"]);
}

#[test]
fn a_press_on_a_current_summary_starts_nothing_and_on_no_topic_answers_404() {
    let (world, phone) = enrolled_with("summary-current", false);
    let topic = thread(&world, "A short thread");
    let path = format!("/api/topics/{topic}/summary");
    ok(&world, &phone, &path, json!({}));
    let jobs = FakeJobRunner::new();
    jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        "The thread asks one thing.\nSTATUS: DONE",
    );
    crate::summaries::tick(&world.store, &world.config, &jobs).unwrap();
    crate::summaries::tick(&world.store, &world.config, &jobs).unwrap();
    let current = ok(&world, &phone, &path, json!({}));
    assert_eq!(current["job"], Value::Null);
    assert_eq!(current["summary"]["pending"], false);
    assert_eq!(current["summary"]["text"], "The thread asks one thing.");
    assert_eq!(current["summary"]["upto"], topic);
    assert_eq!(current["summary"]["error"], Value::Null);
    assert_eq!(jobs.started().len(), 1);
    refused(&world, &phone, "/api/topics/9999/summary", json!({}), "404");
    refused(&world, &phone, &path, json!({"x": 1}), "400");
}

#[test]
fn direct_names_no_standing_topic_yet() {
    let (world, _phone) = enrolled_with("threads-standing", false);
    assert_eq!(
        json_of(&world, "/api/direct/surveyor")["standing"],
        Value::Null
    );
}

#[test]
fn a_roles_plain_reply_asks_the_owner_nothing_and_a_question_or_an_alert_does() {
    let (world, phone) = enrolled_with("threads-who-owes", false);
    let needs_you = || json_of(&world, "/api/nav")["needs_you"].clone();
    let listed = |id: i64| ids(&json_of(&world, "/api/needs-you")).contains(&id);
    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Status?", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    assert_eq!(needs_you(), 0);

    // A plain reply: nothing owed, but the newest post is the role's, so the
    // page shows the thread unread under "Yours, nothing needed".
    let looked = reply(&world, "flywheel", note, "Two lanes running.");
    assert_eq!(needs_you(), 0);
    assert!(!listed(note));
    let row = json_of(&world, "/api/topics");
    let row = row["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(note))
        .unwrap();
    assert_eq!(
        (&row["owes"], &row["last_id"], &row["last_from"]),
        (&json!([]), &json!(looked), &json!("flywheel"))
    );
    // Reading it adds nothing.
    json_of(&world, &format!("/api/topics/{note}"));
    assert_eq!(needs_you(), 0);

    // A question in the same thread holds it in Needs you through replies
    // and reads, until it is answered.
    let asked = world
        .store
        .new_post(&post(
            "flywheel",
            "owner",
            PostKind::Question,
            Some(note),
            &question("Go?"),
        ))
        .unwrap()
        .id;
    assert_eq!(needs_you(), 1);
    assert!(listed(note));
    reply(&world, "flywheel", note, "Also, t-3 merged.");
    json_of(&world, &format!("/api/topics/{note}"));
    assert_eq!(needs_you(), 1);
    ok(
        &world,
        &phone,
        &format!("/api/questions/{asked}/answer"),
        json!({"option": "A"}),
    );
    assert_eq!(needs_you(), 0);
    assert_eq!(
        json_of(&world, &format!("/api/topics/{note}"))["state"],
        "open"
    );

    // An alert to the owner is owed (D-193-1), listed once, and ends when the
    // owner next writes in it.
    let alert = world
        .store
        .new_post(&post(
            "flywheel",
            "owner",
            PostKind::Alert,
            None,
            "Main broke.",
        ))
        .unwrap()
        .id;
    assert_eq!(needs_you(), 1);
    assert!(listed(alert));
    let alerts = json_of(&world, "/api/needs-you")["alerts"].clone();
    assert!(!alerts.to_string().contains("Main broke."), "{alerts}");
    reply(&world, "flywheel", alert, "Looking.");
    assert_eq!(needs_you(), 1);
    ok(
        &world,
        &phone,
        &format!("/api/topics/{alert}/reply"),
        json!({"text": "Thanks."}),
    );
    assert_eq!(needs_you(), 0);
}

#[test]
fn reopen_puts_a_thread_back_in_the_lists_it_was_in_and_refuses_an_open_one() {
    let (world, phone) = enrolled_with("threads-reopen", false);
    open_work(&world, "eval", None);
    let id = placed(&world, "owner", "surveyor", "eval", None, "Is eval green?");
    reply(&world, "surveyor", id, "Checking.");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/mute"),
        json!({"muted": true}),
    );
    let reopen = format!("/api/topics/{id}/reopen");
    refused(&world, &phone, &reopen, json!({}), "409");
    let (_, open) = write(&world, &phone, &reopen, &json!({}));
    assert_eq!(open["error"], "open", "{open}");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/close"),
        json!({}),
    );
    assert!(ids(&json_of(&world, "/api/topics?work=eval")).is_empty());
    assert_eq!(ids(&json_of(&world, "/api/topics?state=closed")), [id]);
    refused(&world, &phone, &reopen, json!({"why": "x"}), "400");
    refused(&world, &phone, "/api/topics/9999/reopen", json!({}), "404");
    let done = ok(&world, &phone, &reopen, json!({}));
    assert_eq!(done["text"], "Reopened");
    // Back in its list, muted, with nothing owed.
    let list = json_of(&world, "/api/topics?work=eval");
    assert_eq!(ids(&list), [id]);
    assert_eq!(list["topics"][0]["muted"], true);
    assert_eq!(list["topics"][0]["owes"], json!([]));
    assert!(ids(&json_of(&world, "/api/topics?state=closed")).is_empty());
    let thread = json_of(&world, &format!("/api/topics/{id}"));
    assert_eq!(thread["state"], "open");
    assert_eq!(thread["closed_at"], Value::Null);
    let kinds: Vec<&str> = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| post["kind"].as_str().unwrap())
        .collect();
    assert_eq!(&kinds[kinds.len() - 2..], ["closed", "event"]);
    assert_eq!(
        thread["posts"].as_array().unwrap().last().unwrap()["text"],
        "The owner reopened this thread"
    );
    refused(&world, &phone, &reopen, json!({}), "409");
}

/// Done is the board's close; the owner's reply to a done thread reopens it
/// and posts in one write, the event before the reply. A role's reply to a
/// closed thread is still refused (Amendment 2026-12-06 (10)).
#[test]
fn the_owners_reply_to_a_done_thread_reopens_it_and_a_roles_is_refused() {
    let (world, phone) = enrolled_with("threads-done-reply", false);
    let id = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Is eval green?", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    reply(&world, "flywheel", id, "Yes.");
    ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/close"),
        json!({}),
    );

    let role = NewPost {
        addressee: None,
        ..post(
            "flywheel",
            "all",
            PostKind::Reply,
            Some(id),
            "One more thing.",
        )
    };
    assert!(matches!(
        world.store.new_post(&role),
        Err(crate::store::StoreError::TopicClosed(_))
    ));
    // A refused reply rolls the reopen back with it.
    refused(
        &world,
        &phone,
        &format!("/api/topics/{id}/reply"),
        json!({"text": "  "}),
        "400",
    );
    assert_eq!(
        json_of(&world, &format!("/api/topics/{id}"))["state"],
        "closed"
    );

    let sent = ok(
        &world,
        &phone,
        &format!("/api/topics/{id}/reply"),
        json!({"text": "Then run it again."}),
    );
    let thread = json_of(&world, &format!("/api/topics/{id}"));
    assert_eq!(thread["state"], "open");
    let posts = thread["posts"].as_array().unwrap();
    let tail: Vec<(&str, &str)> = posts[posts.len() - 3..]
        .iter()
        .map(|post| {
            (
                post["kind"].as_str().unwrap(),
                post["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        tail,
        [
            ("closed", ""),
            ("event", "The owner reopened this thread"),
            ("reply", "Then run it again."),
        ]
    );
    assert_eq!(posts.last().unwrap()["id"], sent["post"]);
    // The role may write again now the thread is open.
    world.store.new_post(&role).unwrap();
}

/// A channel and a role's page draw every thread, open or done: their reads
/// carry closed threads with `state`, 30 to a page by the root's id.
#[test]
fn a_channel_and_a_roles_page_read_45_threads_open_and_closed_in_pages() {
    let (world, phone) = enrolled_with("threads-done-pages", false);
    open_work(&world, "eval", None);
    let mut work = Vec::new();
    let mut direct = Vec::new();
    for n in 0..45 {
        let start = |body: Value| {
            ok(&world, &phone, "/api/topics", body)["topic"]
                .as_i64()
                .unwrap()
        };
        let w = start(json!({"text": format!("Eval {n}."), "work": "eval"}));
        let d = start(json!({"text": format!("Direct {n}."), "to": "flywheel"}));
        if n % 3 == 0 {
            for id in [w, d] {
                ok(
                    &world,
                    &phone,
                    &format!("/api/topics/{id}/close"),
                    json!({}),
                );
            }
        }
        work.push(w);
        direct.push(d);
    }
    let state_of = |n: usize| {
        if n.is_multiple_of(3) {
            "closed"
        } else {
            "open"
        }
    };
    let states = |page: &Value| -> Vec<String> {
        page["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["state"].as_str().unwrap().to_string())
            .collect()
    };
    let want = |range: std::ops::Range<usize>| -> Vec<String> {
        range.map(|n| state_of(n).to_string()).collect()
    };
    for (first, made, more) in [
        (
            "/api/topics?work=eval&state=any&order=started".to_string(),
            &work,
            "/api/topics?work=eval&state=any&order=started&before=",
        ),
        (
            "/api/direct/flywheel".to_string(),
            &direct,
            "/api/direct/flywheel?before=",
        ),
    ] {
        let page = json_of(&world, &first);
        assert_eq!(ids(&page), made[15..].to_vec(), "{first}");
        assert_eq!(states(&page), want(15..45), "{first}");
        assert_eq!(page["next_before"], made[15]);
        let older = json_of(&world, &format!("{more}{}", made[15]));
        assert_eq!(ids(&older), made[..15].to_vec(), "{more}");
        assert_eq!(states(&older), want(0..15), "{more}");
        assert_eq!(older["next_before"], Value::Null);
    }
}

/// A done thread is never unread, even with a role's post the owner has not
/// seen: it is unread while open, and not once closed, in a channel's read,
/// a role's read and the thread's own.
#[test]
fn a_done_thread_with_an_unseen_role_post_is_never_unread() {
    let (world, phone) = enrolled_with("threads-done-unread", false);
    open_work(&world, "eval", None);
    let in_channel = placed(&world, "owner", "surveyor", "eval", None, "Is eval green?");
    let direct = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Run it.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    reply(&world, "surveyor", in_channel, "Green.");
    reply(&world, "flywheel", direct, "On it.");
    let row = |world: &World, url: &str, id: i64| {
        json_of(world, url)["topics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()["unread"]
            .clone()
    };
    let channel_row = |world: &World| {
        row(
            world,
            "/api/topics?work=eval&state=any&order=started",
            in_channel,
        )
    };
    let direct_row = |world: &World| row(world, "/api/direct/flywheel", direct);
    let own =
        |world: &World, id: i64| json_of(world, &format!("/api/topics/{id}"))["unread"].clone();
    assert_eq!(channel_row(&world), true, "open with an unseen role post");
    assert_eq!(direct_row(&world), true, "open with an unseen role post");
    assert_eq!(own(&world, in_channel), true);
    assert_eq!(own(&world, direct), true);
    for id in [in_channel, direct] {
        ok(
            &world,
            &phone,
            &format!("/api/topics/{id}/close"),
            json!({}),
        );
    }
    assert_eq!(channel_row(&world), false);
    assert_eq!(direct_row(&world), false);
    assert_eq!(own(&world, in_channel), false);
    assert_eq!(own(&world, direct), false);
    // The count the lists carry agrees.
    let nav = json_of(&world, "/api/nav");
    assert_eq!(nav["works"][0]["unread"], 0);
    let flywheel = nav["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["role"] == "flywheel")
        .unwrap();
    assert_eq!(flywheel["unread"], 0);
}

#[test]
fn a_rename_stores_the_title_writes_the_event_and_changes_every_read() {
    let (world, phone) = enrolled_with("threads-rename", false);
    let first = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Old name.\nMore words.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let path = format!("/api/topics/{first}/title");
    let reply = ok(&world, &phone, &path, json!({"title": "  New name  "}));
    assert_eq!(reply["ok"], true, "{reply}");

    let thread = json_of(&world, &format!("/api/topics/{first}"));
    assert_eq!(thread["title"], "New name");
    let event = thread["posts"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&event["kind"], &event["sender"]),
        (&json!("event"), &json!("yardd"))
    );
    assert_eq!(
        event["text"],
        "The owner renamed this thread from Old name."
    );
    assert_eq!(
        thread["posts"][0]["text"], "Old name.\nMore words.",
        "posts stay as written"
    );
    let listed = json_of(&world, "/api/topics?all=1");
    let row = listed["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == first)
        .unwrap()
        .clone();
    assert_eq!(row["title"], "New name");

    // A role renames a thread it is a member of; its event names it.
    let event = world
        .store
        .rename_topic(first, "flywheel", "Newer name")
        .unwrap();
    assert_eq!(event.body, "Flywheel renamed this thread from New name");
    assert_eq!(world.store.topic(first).unwrap().title(), "Newer name");
    // A role that is not a member is refused.
    assert!(
        world
            .store
            .rename_topic(first, "switchyard", "Mine")
            .is_err()
    );

    // The bounds: empty, over 120 bytes, more than one line.
    for title in ["   ", &"x".repeat(121), "one\ntwo"] {
        let (code, value) = write(&world, &phone, &path, &json!({ "title": title }));
        assert_eq!((code.as_str(), &value["error"]), ("400", &json!("title")));
    }
    ok(&world, &phone, &path, json!({"title": "x".repeat(120)}));

    // A closed topic is refused, and nothing changes.
    ok(
        &world,
        &phone,
        &format!("/api/topics/{first}/close"),
        json!({"text": ""}),
    );
    let before = world.store.topic(first).unwrap();
    let (code, value) = write(&world, &phone, &path, &json!({"title": "Late"}));
    assert_eq!((code.as_str(), &value["error"]), ("409", &json!("closed")));
    assert_eq!(world.store.topic(first).unwrap(), before);
}

#[test]
fn starting_a_thread_to_several_roles_tags_each_and_each_owes() {
    let (world, phone) = enrolled_with("threads-several", false);
    let open = "/api/topics";
    let posts = || {
        world
            .store
            .posts_since(crate::types::Timestamp(0))
            .unwrap()
            .len()
    };

    // An unknown name in the list, and an empty list: nothing is written.
    let before = posts();
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "to": ["flywheel", "nobody"]}),
        "400",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "to": []}),
        "400",
    );
    refused(
        &world,
        &phone,
        open,
        json!({"text": "Hi.", "to": ["flywheel", "switchyard"], "work": "eval"}),
        "400",
    );
    assert_eq!(posts(), before);

    // Two roles, one named twice: addressed to `all`, each tagged once and
    // each owes. It is in no role's Direct view.
    let reply = ok(
        &world,
        &phone,
        open,
        json!({"text": "Both of you?", "to": ["flywheel", "switchyard", "flywheel"]}),
    );
    assert_eq!(reply["text"], "Thread started with flywheel, switchyard");
    let several = reply["topic"].as_i64().unwrap();
    let thread = json_of(&world, &format!("/api/topics/{several}"));
    assert_eq!(thread["to"], "all");
    assert_eq!(thread["owes"], json!(["flywheel", "switchyard"]));
    assert_eq!(
        thread["members"],
        json!(["flywheel", "owner", "switchyard"]),
        "{thread}"
    );
    assert_eq!(world.store.post(several).unwrap().tags.len(), 2);
    for role in ["flywheel", "switchyard"] {
        let direct = json_of(&world, &format!("/api/direct/{role}"));
        assert!(!ids(&direct).contains(&several), "{direct}");
    }

    // A list of one is the string form: addressed to that role.
    let one = ok(
        &world,
        &phone,
        open,
        json!({"text": "Just you.", "to": ["flywheel"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let thread = json_of(&world, &format!("/api/topics/{one}"));
    assert_eq!(thread["to"], "flywheel");
    assert_eq!(thread["owes"], json!(["flywheel"]));
}

#[test]
fn a_card_from_yardd_says_it_is_a_card_whether_or_not_it_has_a_detail() {
    use crate::store::cards::Card;

    let (world, _phone) = enrolled_with("threads-card-flag", false);
    let card = |first: &str, detail: Option<&str>| {
        let card = Card {
            first: first.to_string(),
            detail: detail.map(str::to_string),
            ..Card::default()
        };
        world
            .store
            .write_card(PostKind::Alert, "owner", None, None, &card)
            .unwrap()
            .id
    };
    let plain = card("GitHub has not answered for o/r for 45 minutes", None);
    let detailed = card("Fix it (t-5) is stopped: CI failed", Some("seen: red"));
    let read = |id: i64| json_of(&world, &format!("/api/topics/{id}"))["posts"][0].clone();
    let (plain, detailed) = (read(plain), read(detailed));
    assert_eq!(plain["card_rule"], true, "{plain}");
    assert_eq!(plain["detail"], Value::Null, "{plain}");
    assert_eq!(detailed["card_rule"], true, "{detailed}");
    assert_eq!(detailed["detail"], "seen: red", "{detailed}");
    open_work(&world, "eval", None);
    let owner = placed(&world, "owner", "surveyor", "eval", None, "A note");
    let note = json_of(&world, &format!("/api/topics/{owner}"))["posts"][0].clone();
    assert_eq!(note["card_rule"], false, "{note}");
    assert_eq!(note["detail"], Value::Null, "{note}");
}

/// A needs-you row names its channel (D-297-3), and a nav `direct` row
/// says when the owner last had a thread with the role, `null` with none.
#[test]
fn needs_you_rows_name_their_work_and_direct_rows_their_last_post() {
    let (world, _phone) = enrolled_with("threads-needs-work", false);
    open_work(&world, "eval", None);
    open_work(&world, "flaky-tests", Some("switchyard"));
    let asked = |work: Option<&str>, key: Option<&str>, title: &str| {
        world
            .store
            .new_post_placed(
                &post(
                    "surveyor",
                    "owner",
                    PostKind::Question,
                    None,
                    &question(title),
                ),
                &[],
                &[],
                work,
                key,
            )
            .unwrap()
            .id
    };
    let in_work = asked(Some("eval"), None, "In a piece of work?");
    let in_stream = asked(Some("flaky-tests"), Some("t1"), "In a stream?");
    let in_general = asked(None, None, "In General?");
    let needs = json_of(&world, "/api/needs-you");
    let work_of = |id: i64| {
        needs["topics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} is owed: {needs}"))["work"]
            .clone()
    };
    assert_eq!(work_of(in_work), "eval");
    assert_eq!(work_of(in_stream), "flaky-tests");
    assert_eq!(work_of(in_general), Value::Null);

    // The surveyor's questions to the owner outside any work are Direct
    // threads; the flywheel has none.
    let nav = json_of(&world, "/api/nav");
    let last_at = |role: &str| {
        nav["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == role)
            .unwrap()["last_at"]
            .clone()
    };
    assert!(last_at("surveyor").is_i64(), "{nav}");
    assert_eq!(last_at("flywheel"), Value::Null);
    let direct = json_of(&world, "/api/direct/surveyor");
    let newest = direct["topics"][0]["last_at"].clone();
    assert_eq!(last_at("surveyor"), newest, "{direct}");
}

/// `body` sent to `path` with `method` in `phone`'s session: the status and
/// the JSON reply.
fn sent(
    world: &World,
    phone: &Authenticator,
    method: &str,
    path: &str,
    body: &Value,
) -> (String, Value) {
    let answer = request(
        world.addr,
        Some(&phone.session),
        method,
        path,
        &body.to_string(),
        None,
    );
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// The owner reacts and takes a reaction back through the console, in the
/// session tier; a thread read draws each post's reactions and an entry its
/// root's (console-api.md Amendment 22, ticket 64).
#[test]
fn the_owner_reacts_and_the_thread_reads_draw_reactions() {
    let (world, phone) = enrolled_with("threads-reactions", true);
    let root = world
        .store
        .new_post(&post(
            "surveyor",
            "flywheel",
            PostKind::Note,
            None,
            "Merge it.",
        ))
        .unwrap()
        .id;
    let answer = reply(&world, "flywheel", root, "Merged.");
    let path = format!("/api/posts/{answer}/reactions");
    world.store.react(root, "flywheel", "+1").unwrap();
    // The owner is no member of this thread, reacts, and is not made one.
    let members = world.store.members(root).unwrap();
    let (code, value) = sent(&world, &phone, "POST", &path, &json!({"emoji": "🎉"}));
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["ok"], true);
    sent(&world, &phone, "POST", &path, &json!({"emoji": "🎉"}));
    assert_eq!(world.store.members(root).unwrap(), members);
    let thread = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(
        thread["reactions"],
        json!([{"emoji": "+1", "by": ["flywheel"]}])
    );
    let posts = thread["posts"].as_array().unwrap();
    assert_eq!(
        posts[0]["reactions"],
        json!([{"emoji": "+1", "by": ["flywheel"]}])
    );
    assert_eq!(
        posts[1]["reactions"],
        json!([{"emoji": "🎉", "by": ["owner"]}])
    );
    let listed = json_of(&world, "/api/topics?all=1&state=any");
    let row = listed["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == root)
        .unwrap()
        .clone();
    assert_eq!(
        row["reactions"],
        json!([{"emoji": "+1", "by": ["flywheel"]}])
    );
    // Taken back by a DELETE with the same body; one not there is nothing.
    for _ in 0..2 {
        let (code, value) = sent(&world, &phone, "DELETE", &path, &json!({"emoji": "🎉"}));
        assert_eq!(code, "200", "{value}");
    }
    let thread = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(thread["posts"][1]["reactions"], json!([]));
    // Anything but one emoji or +1 is refused in the same words.
    for emoji in ["ab", ":+1:", "👍👍"] {
        for method in ["POST", "DELETE"] {
            let (code, value) = sent(&world, &phone, method, &path, &json!({"emoji": emoji}));
            assert_eq!(code, "400", "{method} {emoji}: {value}");
            assert_eq!(value["error"], "a reaction is one emoji, or +1");
        }
    }
    let (code, _) = sent(&world, &phone, "PUT", &path, &json!({"emoji": "+1"}));
    assert_eq!(code, "405");
}

/// A role's reaction to the owner's post marks the thread unread, in the
/// thread row and the Direct count, with no post; opening the thread clears
/// it though the newest post is the same, and removing it ends it (D-448-1).
#[test]
fn a_reaction_to_the_owners_post_marks_the_thread_unread_until_it_is_opened() {
    let (world, phone) = enrolled_with("threads-reaction-unread", false);
    let note = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Run it.", "to": "flywheel"}),
    )["topic"]
        .as_i64()
        .unwrap();
    let row = |world: &World| json_of(world, "/api/direct/flywheel")["topics"][0]["unread"].clone();
    let nav_unread = |world: &World| {
        json_of(world, "/api/nav")["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == "flywheel")
            .unwrap()["unread"]
            .clone()
    };
    assert_eq!(row(&world), false);
    // The owner's own reaction marks nothing.
    world.store.react(note, "owner", "👀").unwrap();
    assert_eq!(row(&world), false);
    world.clock.advance(std::time::Duration::from_secs(1));
    world.store.react(note, "flywheel", "+1").unwrap();
    assert_eq!(row(&world), true);
    assert_eq!(nav_unread(&world), 1);
    world.clock.advance(std::time::Duration::from_secs(1));
    ok(
        &world,
        &phone,
        &format!("/api/topics/{note}/seen"),
        json!({"post": note}),
    );
    assert_eq!(row(&world), false);
    assert_eq!(nav_unread(&world), 0);
    // A later reaction marks it again; its removal ends the mark.
    world.clock.advance(std::time::Duration::from_secs(1));
    world.store.react(note, "flywheel", "🎉").unwrap();
    assert_eq!(row(&world), true);
    world.store.unreact(note, "flywheel", "🎉").unwrap();
    assert_eq!(row(&world), false);
    // No notification goes to the owner.
    world.clock.advance(std::time::Duration::from_secs(10));
    assert!(world.store.send_reactions().unwrap().is_empty());
}

/// Amendment 22, "Channels are not tied to tickets": a ticket read lists
/// each thread with a post naming `t-<n>`, once, with its title and place.
#[test]
fn a_ticket_read_lists_the_threads_that_name_it() {
    let world = world("ticket-threads", Duration::from_secs(5));
    let ticket = super::tickets::ticket_n(&world, 45, "example/yard", "A ticket", "", None);
    open_work(&world, "eval", None);
    let channel = placed(
        &world,
        "surveyor",
        "all",
        "eval",
        None,
        "About t-45: the fix",
    );
    let direct = world
        .store
        .new_post(&post(
            "flywheel",
            "owner",
            PostKind::Note,
            None,
            "A look at (t-45).",
        ))
        .unwrap()
        .id;
    reply(&world, "owner", direct, "Still t-45.");
    // A longer number, or the name inside a word, is not the ticket.
    placed(
        &world,
        "surveyor",
        "all",
        "eval",
        None,
        "About t-451 and xt-45",
    );
    let general = world
        .store
        .new_post(&post(
            "surveyor",
            "all",
            PostKind::Note,
            None,
            "t-45, then t-46",
        ))
        .unwrap()
        .id;
    let read = json_of(&world, &format!("/api/tickets/{ticket}"));
    assert_eq!(
        read["threads"],
        json!([
            {"topic": channel, "title": "About t-45: the fix", "place": "#eval"},
            {"topic": direct, "title": "A look at (t-45).", "place": "flywheel"},
            {"topic": general, "title": "t-45, then t-46", "place": "General"},
        ])
    );
}

/// An action ("Stopped t-45") and a standalone report naming the ticket are
/// in no thread: a ticket read skips them and still answers.
#[test]
fn a_ticket_read_skips_an_action_and_a_standalone_report_that_name_it() {
    let world = world("ticket-threads-loose", Duration::from_secs(5));
    let ticket = super::tickets::ticket_n(&world, 45, "example/yard", "A ticket", "", None);
    world
        .store
        .action_post("owner", Some(ticket), "Stopped t-45")
        .unwrap();
    world
        .store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Report,
            None,
            "Done with t-45",
        ))
        .unwrap();
    let general = world
        .store
        .new_post(&post(
            "surveyor",
            "all",
            PostKind::Note,
            None,
            "Thread on t-45",
        ))
        .unwrap()
        .id;
    let read = json_of(&world, &format!("/api/tickets/{ticket}"));
    assert_eq!(
        read["threads"],
        json!([{"topic": general, "title": "Thread on t-45", "place": "General"}])
    );
}

/// A General thread the owner tagged to the triage role has two members but
/// is not Direct, so a ticket read places it in General as the topic
/// endpoints do.
#[test]
fn a_ticket_read_places_a_triage_tagged_general_thread_in_general() {
    let (world, phone) = enrolled_with("ticket-threads-tag", false);
    let ticket = super::tickets::ticket_n(&world, 45, "example/yard", "A ticket", "", None);
    let tagged = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Surveyor, about t-45?", "work": null, "to": null, "tags": ["surveyor"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let direct = ok(
        &world,
        &phone,
        "/api/topics",
        json!({"text": "Hi, t-45", "to": "surveyor", "tags": ["surveyor"]}),
    )["topic"]
        .as_i64()
        .unwrap();
    let read = json_of(&world, &format!("/api/tickets/{ticket}"));
    assert_eq!(
        read["threads"],
        json!([
            {"topic": tagged, "title": "Surveyor, about t-45?", "place": "General"},
            {"topic": direct, "title": "Hi, t-45", "place": "surveyor"},
        ])
    );
}

/// t-439: a General thread whose one tag is the triage role adds no member,
/// since the triage role is already its addressee; the root's tag still keeps
/// it in General and out of Direct.
#[test]
fn a_general_thread_tagging_only_the_triage_role_stays_in_general() {
    let (world, phone) = enrolled_with("threads-tag-triage", false);
    let start = |body: Value| {
        ok(&world, &phone, "/api/topics", body)["topic"]
            .as_i64()
            .unwrap()
    };
    let tagged =
        start(json!({"text": "Surveyor, a look?", "work": null, "to": null, "tags": ["surveyor"]}));
    let untagged = start(json!({"text": "Where does this go?"}));
    // Sent `to` the role and tagging it, as the Direct composer does when the
    // owner picks its own role: not a triage note, so still Direct.
    let explicit = start(json!({"text": "Hi", "to": "surveyor", "tags": ["surveyor"]}));
    let read = json_of(&world, &format!("/api/topics/{tagged}"));
    assert_eq!(read["members"], json!(["owner", "surveyor"]));
    assert_eq!(read["root_tags"], json!(["surveyor"]));
    assert_eq!(read["triage_note"], true);
    assert_eq!(ids(&json_of(&world, "/api/topics?general=1")), [tagged]);
    let mut direct = ids(&json_of(&world, "/api/direct/surveyor"));
    direct.sort();
    assert_eq!(
        direct,
        [untagged, explicit],
        "the untagged and the explicitly addressed threads are still Direct"
    );
    assert_eq!(json_of(&world, "/api/nav")["general"]["open"], 1);
}

#[test]
fn direct_names_the_standing_topic_and_the_composer_replies_in_it_even_when_a_role_is_tagged_in() {
    let (world, phone) = enrolled_with("threads-standing-open", false);
    let roles = world.config.role_names();
    world.store.open_standing_topics(&roles).unwrap();
    let standing = world.store.standing_topic("flywheel").unwrap().unwrap();
    let direct = json_of(&world, "/api/direct/flywheel");
    assert_eq!(direct["standing"], json!(standing));
    let listed = |direct: &Value| -> Vec<i64> {
        direct["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect()
    };
    assert!(listed(&direct).contains(&standing));
    // A newer split topic exists, and the composer still writes in the standing one.
    let newer = world
        .store
        .new_post(&post("flywheel", "owner", PostKind::Note, None, "A matter"))
        .unwrap()
        .id;
    assert_ne!(newer, standing);
    let sent = ok(
        &world,
        &phone,
        &format!("/api/topics/{standing}/reply"),
        json!({"text": "Hello again."}),
    );
    assert_eq!(
        world.store.topic(standing).unwrap().replies.len(),
        1,
        "{sent}"
    );
    // The role tags another role in: the topic has three members, and stays in Direct.
    world
        .store
        .new_post_placed(
            &NewPost {
                addressee: None,
                ..post("flywheel", "all", PostKind::Reply, Some(standing), "Look.")
            },
            &["surveyor".to_string()],
            &[],
            None,
            None,
        )
        .unwrap();
    assert_eq!(world.store.topic(standing).unwrap().members.len(), 3);
    let direct = json_of(&world, "/api/direct/flywheel");
    assert!(listed(&direct).contains(&standing), "{direct}");
}
