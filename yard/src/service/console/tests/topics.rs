//! `GET /api/needs-you`, `GET /api/topics` and `GET /api/topics/{id}`
//! through a socket, from a store seeded with the fixtures' topics under
//! the fixtures' ids.

use std::time::Duration;

use super::tickets::{append, at, json_of, rebuilt, sha, ticket, ticket_n};
use super::*;
use crate::conductor::Event;
use crate::ports::git::Worktree;
use crate::store::{NewPost, PostKind, ReviewKind};
use crate::types::{FindingId, JobId, PrNumber, ReviewId, TicketId};

pub(super) const Q1: &str = r#"{"topic": "fiber", "keep_list": false, "title": "When a pane is renamed, should its tab show the new name only, or the name plus the running command?", "context": ["t-49 makes a renamed pane's tab title follow the new name. Today the tab keeps the command name.", "No doc, ADR or decision says what the tab shows after a rename. docs/tabs.md covers unnamed panes only.", "The lane is parked on this answer. It holds no slot while it waits."], "options": [{"key": "A", "label": "New name only", "recommended": true, "body": ["The tab shows the name you gave the pane and nothing else. The name is what you chose, and showing it alone respects that.", "Short titles fit. With 6 tabs open, a 'name · command' title is cut at about 9 characters on a laptop screen; a name alone rarely is.", "You lose sight, at a glance, of which renamed pane is running a build. The command stays one hover away in the tab's tooltip, which t-49 keeps."]}, {"key": "B", "label": "Name plus running command", "recommended": false, "body": ["The tab shows the name, a dot, then the command running in the pane, the way an unnamed pane shows its command today.", "You see who the pane is and what it is doing without hovering, and renamed and unnamed tabs read the same way.", "Titles are cut early with many tabs, so the name you chose may be the part that is lost. People are likely to ask for a setting to hide the command."]}, {"key": "C", "label": "Name, with the command only while it runs", "recommended": false, "body": ["The tab shows the name alone at a prompt, and the name plus the command while a command runs.", "A long build is visible at a glance, and an idle pane keeps its short title.", "The title changes width as commands start and stop, so the tabs shift under the pointer. t-49 would need to watch the pane's foreground process, which it does not do today."]}], "recommendation": "A. Renaming is an explicit choice, and the tooltip keeps the command available. Surveyor would write the answer into docs/tabs.md in the same PR."}"#;
pub(super) const Q2: &str = r#"{"topic": "Install yardd as a boot service on the box", "keep_list": true, "title": "May I install yardd as a systemd service on the box, so it starts at boot with no login?", "context": ["Keep list: anything that keeps running after a session ends is yours to approve.", "The unit starts yardd at boot under its own user, restarts it on crash, and puts lanes in a slice with a memory ceiling.", "Without it, a reboot stops every lane until someone logs in and starts yardd by hand. Spec 4.9 requirement 2."], "options": [{"key": "A", "label": "Install it now", "recommended": true, "for": ["Meets the boot requirement today; the next reboot will not stop lanes.", "Removal is one command and leaves no data behind.", "Lets the first slice test the open item: do the roles come back with nobody logged in."], "against": ["A unit with a wrong memory ceiling could starve lanes until it is tuned."]}, {"key": "B", "label": "Wait until the slice test passes on a spare user", "recommended": false, "for": ["Tests the unit file without touching the live service.", "No change to the box until the result is known."], "against": ["Takes about a day longer, and a reboot meanwhile stops all lanes.", "The spare user does not have the real lane permissions, so the test proves less."]}], "recommendation": "A. The unit is reversible in one step, and the risk it removes (a reboot stopping the factory) is the larger one."}"#;
pub(super) const Q95: &str = r#"{"topic": "Mac lanes on battery", "keep_list": false, "title": "Should lanes on the Mac pause while it runs on battery?", "context": ["Two Mac lanes ran down the battery to 9% on 1 December.", "The worker can read the power source each time it takes a launch order."], "options": [{"key": "A", "label": "Pause on battery", "recommended": true, "for": ["The Mac stays usable away from power."], "against": ["Lanes wait while the Mac is unplugged."]}, {"key": "B", "label": "Keep launching", "recommended": false, "for": ["No lane waits."], "against": ["The battery can run out mid-build."]}], "recommendation": "A. A flat battery costs more than a wait."}"#;
pub(super) const N100: &str = "Can t-55 go before t-56? It is the smaller change.";
pub(super) const N101: &str = "Is t-58 small enough to skip a plan?";
pub(super) const N102: &str =
    "Why is t-58 behind t-56? It is fiber and touches nothing in the dispatcher.";
pub(super) const N103: &str =
    "Check the Mac's free disk before the next Mac lane. It was at 88% yesterday.";
pub(super) const A199: &str = "A. Pause on battery";
pub(super) const R203: &str =
    "No: t-58 touches 2 modules, so it gets a plan first. I have asked for one.";
pub(super) const C204: &str = "Fine, plan first.";
pub(super) const R211: &str = "Yes. t-55 takes the next free lane; t-56 still waits on t-38. Say if you want t-56 first instead.";
pub(super) const R212: &str =
    "With A, does the tooltip still show the command while it runs, or only once it exits?";
pub(super) const R214: &str = "While it runs: t-49 keeps the tooltip as it is today, the command and its start time. Once it exits the tooltip shows the exit code.";

/// Writes posts in id order, filling the gaps up to an id with reports
/// between roles, which the console never shows.
struct Board<'a> {
    world: &'a World,
    next: i64,
}

impl Board<'_> {
    fn write(&mut self, new: NewPost) -> i64 {
        let id = self.world.store.new_post(&new).unwrap().id;
        assert_eq!(id, self.next);
        self.next += 1;
        id
    }

    fn fill_to(&mut self, id: i64) {
        // A filler is a press: a post in no thread.
        while self.next < id {
            let filler = self.world.store.action_post("flywheel", None, "Filler.");
            assert_eq!(filler.unwrap().id, self.next);
            self.next += 1;
        }
    }

    /// A root post with id `id`.
    fn root(&mut self, id: i64, new: NewPost) {
        self.fill_to(id);
        self.write(new);
    }

    /// A reply or answer with id `id`, to `reply_to`.
    fn reply(&mut self, id: i64, sender: &str, kind: PostKind, reply_to: i64, body: &str) {
        self.fill_to(id);
        self.write(NewPost {
            addressee: None,
            reply_to: Some(reply_to),
            ..post(sender, "all", kind, body)
        });
    }

    /// `yardd`'s resolving event with id `id`: a thread is never closed,
    /// and `by` no longer resolves one.
    fn close(&mut self, id: i64, _by: &str, topic: i64, text: &str) {
        self.fill_to(id);
        let closed = self
            .world
            .store
            .resolve_topic(topic, "yardd", Some(text))
            .unwrap();
        assert_eq!(closed.id, id);
        self.next += 1;
    }
}

fn post(sender: &str, to: &str, kind: PostKind, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn about(new: NewPost, ticket: TicketId) -> NewPost {
    NewPost {
        ticket: Some(ticket),
        ..new
    }
}

/// A question body with `title`.
fn question(title: &str) -> String {
    json!({
        "topic": "yard",
        "keep_list": false,
        "title": title,
        "context": [],
        "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}],
        "recommendation": "A.",
    })
    .to_string()
}

/// A record that has `fixes` finished rounds and waits at the fix step: the
/// next round is `fixes + 1`.
fn to_fix(world: &World, id: TicketId, fixes: u32) {
    let checked = |commit: &str| {
        [
            Event::Checked {
                job: JobId(2),
                commit: sha(commit),
                receipt: None,
            },
            Event::Pushed {
                commit: sha(commit),
            },
            Event::CiPassed {
                commit: sha(commit),
            },
        ]
    };
    let review = |kind, findings: &[i64]| Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: sha("c"),
        findings: findings.iter().copied().map(FindingId).collect(),
        kind,
        causes: Vec::new(),
    };
    let mut events = vec![
        Event::Claimed {
            holder: holder("box"),
            worktree: Worktree {
                path: "wt".into(),
                branch: "lane".to_string(),
            },
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(1),
            commit: sha("c"),
            node: None,
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    events.extend(checked("c"));
    events.push(review(ReviewKind::Code, &[1]));
    events.push(review(ReviewKind::Behaviour, &[]));
    for round in 1..=fixes {
        let commit = format!("f{round}");
        events.push(Event::Fixed {
            job: JobId(4),
            commit: sha(&commit),
            round,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(checked(&commit));
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: sha(&commit),
            // A new finding each round: one left open twice parks the
            // ticket `finding_stuck`.
            open: vec![FindingId(i64::from(round) + 1)],
            surveyor: Vec::new(),
            causes: Default::default(),
            failed: Vec::new(),
            refused: Vec::new(),
        });
    }
    append(world, id, &events);
}

/// The tickets `needs-you` raises a round alert for.
fn round_alerts(world: &World) -> Vec<(String, String)> {
    let needs = json_of(world, "/api/needs-you");
    needs["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|alert| alert["kind"] == "alert" && alert["topic"].is_null())
        .map(|alert| {
            (
                alert["ticket"].as_str().unwrap().to_string(),
                alert["text"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn ids(list: &Value) -> Vec<i64> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|topic| topic["id"].as_i64().unwrap())
        .collect()
}

#[test]
fn topic_reads_rebuild_the_fixtures() {
    let world = world("topics", Duration::from_secs(5));
    let t38 = ticket_n(&world, 38, "example/fiber", "Split the panes", "", None);
    let t44 = ticket_n(&world, 44, "example/fiber", "Scrollback", "", None);
    let t49 = ticket_n(&world, 49, "example/fiber", "Renamed panes", "", Some(5290));
    let t58 = ticket_n(&world, 58, "example/fiber", "Tab order", "", None);
    // 00:00 UTC is 1_796_169_600_000; every post is from today.
    at(&world, 1_796_188_000_000);
    let mut board = Board {
        world: &world,
        next: 1,
    };
    board.root(
        1,
        about(post("surveyor", "owner", PostKind::Question, Q1), t49),
    );
    at(&world, 1_796_190_000_000);
    board.root(2, post("switchyard", "owner", PostKind::Question, Q2));
    at(&world, 1_796_192_000_000);
    board.root(95, post("switchyard", "owner", PostKind::Question, Q95));
    at(&world, 1_796_195_000_000);
    board.root(100, post("owner", "flywheel", PostKind::Post, N100));
    at(&world, 1_796_198_000_000);
    board.root(101, post("owner", "surveyor", PostKind::Post, N101));
    at(&world, 1_796_200_000_000);
    board.root(
        102,
        about(post("owner", "flywheel", PostKind::Post, N102), t58),
    );
    at(&world, 1_796_202_000_000);
    board.root(103, post("owner", "switchyard", PostKind::Post, N103));
    at(&world, 1_796_204_000_000);
    board.reply(199, "owner", PostKind::Answer, 95, A199);
    at(&world, 1_796_206_000_000);
    board.reply(203, "surveyor", PostKind::Post, 101, R203);
    at(&world, 1_796_207_000_000);
    board.close(204, "owner", 203, C204);
    at(&world, 1_796_210_000_000);
    board.reply(211, "flywheel", PostKind::Post, 100, R211);
    at(&world, 1_796_213_000_000);
    board.reply(212, "owner", PostKind::Post, 1, R212);
    at(&world, 1_796_216_000_000);
    // Three rounds done: round 4 is starting, though its fix has not run.
    to_fix(&world, t44, 3);
    at(&world, 1_796_218_500_000);
    board.reply(214, "surveyor", PostKind::Post, 1, R214);
    at(&world, 1_796_219_700_000);
    board.root(
        215,
        about(
            post(
                "flywheel",
                "owner",
                PostKind::Alert,
                "t-38 parked twice on the same step: merge conflict after updating from main.",
            ),
            t38,
        ),
    );
    at(&world, 1_796_220_900_000);

    let needs = json_of(&world, "/api/needs-you");
    rebuilt("needs-you.json", &needs);
    // Oldest first by the last post: 2 (asked), 1 (surveyor replied, its
    // question still open), 215 (the alert to the owner, a topic root). 100,
    // where flywheel only replied to the owner's note, asks the owner nothing.
    assert_eq!(ids(&needs["topics"]), [2, 1, 215]);
    let alerts: Vec<(&str, &Value, &Value)> = needs["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|alert| {
            (
                alert["kind"].as_str().unwrap(),
                &alert["ticket"],
                &alert["topic"],
            )
        })
        .collect();
    // A role that has not replied to a note is no alert.
    assert_eq!(alerts, [("alert", &json!("t-44"), &Value::Null)]);

    let open = json_of(&world, "/api/topics");
    assert_eq!(ids(&open["topics"]), [2, 102, 103, 100, 1, 215]);
    assert_eq!(open["next_before"], Value::Null);
    let closed = json_of(&world, "/api/topics?state=closed");
    assert_eq!(ids(&closed["topics"]), [101, 95]);
    assert_eq!(closed["next_before"], Value::Null);

    // Every topic, with the id of the post that closed it.
    let mut every = Vec::new();
    for summary in open["topics"]
        .as_array()
        .unwrap()
        .iter()
        .chain(closed["topics"].as_array().unwrap())
    {
        let id = summary["id"].as_i64().unwrap();
        let one = json_of(&world, &format!("/api/topics/{id}"));
        rebuilt(&format!("topics/{id}.json"), &one);
        let mut summary = summary.clone();
        summary["closed_post"] = match summary["state"] == "closed" {
            true => one["posts"].as_array().unwrap().last().unwrap()["id"].clone(),
            false => Value::Null,
        };
        every.push(summary);
    }
    rebuilt(
        "topics.json",
        &json!({ "topics": every, "next_before": null }),
    );

    let one = json_of(&world, "/api/topics/214");
    assert_eq!(one["id"], 1);
    assert_eq!(one["label"], "fiber");
    assert_eq!(one["posts"][0]["text"], one["title"]);
    assert_eq!(one["replies"], 2);
    assert_eq!(one["last"], R214);
    assert_eq!(one["question"]["options"][0]["key"], "A");
    // An option written in prose returns its body; one written with for and
    // against returns those and no body (console-api.md Amendment 20).
    let options = one["question"]["options"].as_array().unwrap();
    assert_eq!(options.len(), 3);
    for option in options {
        assert_eq!(option["body"].as_array().map(Vec::len), Some(3), "{option}");
    }
    let argued = json_of(&world, "/api/topics/2");
    let option = &argued["question"]["options"][0];
    assert!(option.get("body").is_none(), "{option}");
    assert!(!option["for"].as_array().unwrap().is_empty());
    assert!(!option["against"].as_array().unwrap().is_empty());
    let note = json_of(&world, "/api/topics/102");
    assert_eq!(note["label"], "fiber");
    assert_eq!(note["question"], Value::Null);
    // A thread is settled by `yardd`'s resolving event, never by a close.
    let closed = json_of(&world, "/api/topics/101");
    assert_eq!(
        (&closed["closed_by"], &closed["closed_at"], &closed["owes"]),
        (&json!("yardd"), &json!(1_796_207_000_000_i64), &json!([]))
    );
    // A filler press is in no topic.
    assert_eq!(status(&owner_get(&world, "/api/topics/3")), "404");
}

/// A permission request as `GET /api/topics/{id}` reads it, over the socket: the app's own
/// tests read this file, so what they draw is what the server gives.
#[test]
fn a_permission_thread_is_read_with_its_request_and_rebuilds_its_fixture() {
    use crate::store::{Asked, PermissionAsk};
    let world = world("permission-read", Duration::from_secs(5));
    let activation =
        crate::store::journal_tests::running(&world.store, "flywheel", "topic:1", None);
    at(&world, 1_796_188_000_000);
    let ask = |input: &str| PermissionAsk {
        activation,
        tool: "Bash".to_string(),
        input: input.to_string(),
        removed: 1,
        reason: "The release needs the tag pushed.".to_string(),
        session: None,
        input_hash: "h".to_string(),
    };
    let Asked::Waiting(earlier) = world
        .store
        .ask_permission(&ask("git push origin v1.2"), 600_000, 5)
        .unwrap()
    else {
        panic!("over the limit");
    };
    world
        .store
        .answer_permission(earlier.id, true, None, "owner")
        .unwrap();
    at(&world, 1_796_188_100_000);
    let Asked::Waiting(request) = world
        .store
        .ask_permission(&ask("git push origin v1.2"), 600_000, 5)
        .unwrap()
    else {
        panic!("over the limit");
    };
    at(&world, 1_796_188_200_000);
    let read = json_of(&world, &format!("/api/topics/{}", request.post.unwrap()));
    let card = &read["posts"][0]["permission"];
    assert_eq!(card["state"], "waiting");
    assert_eq!(card["tool"], "Bash");
    assert_eq!(card["hidden"], 1);
    assert_eq!(card["asked_before"], 1);
    assert_eq!(card["input_more"], false);
    rebuilt("server/permission.json", &read);
}

/// A request whose input is over 2,000 bytes: the thread carries the first 2,000 and
/// `input_more`, and `GET /api/permissions/{id}` the whole. The app's tests read both files.
#[test]
fn a_long_permission_input_is_cut_in_the_thread_and_whole_at_its_own_read() {
    use crate::store::{Asked, PermissionAsk};
    let world = world("permission-long", Duration::from_secs(5));
    let activation =
        crate::store::journal_tests::running(&world.store, "flywheel", "topic:1", None);
    at(&world, 1_796_188_000_000);
    let input = format!("echo {} && git push origin v1.2", "x".repeat(2400));
    let Asked::Waiting(request) = world
        .store
        .ask_permission(
            &PermissionAsk {
                activation,
                tool: "Bash".to_string(),
                input: input.clone(),
                removed: 0,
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
    at(&world, 1_796_188_200_000);
    let read = json_of(&world, &format!("/api/topics/{}", request.post.unwrap()));
    let card = &read["posts"][0]["permission"];
    assert_eq!(card["input_more"], true);
    assert_eq!(card["input"].as_str().unwrap().len(), 2000);
    let whole = json_of(&world, &format!("/api/permissions/{}", request.id));
    assert_eq!(whole["input"], input.as_str());
    assert_eq!(status(&owner_get(&world, "/api/permissions/999")), "404");
    assert_eq!(status(&owner_get(&world, "/api/permissions/x")), "404");
    rebuilt("server/permission-long.json", &read);
    rebuilt("server/permission-input.json", &whole);
}

/// An expired request's thread is closed, yet stays in Needs you, owed by the owner and counted
/// in `nav`, until the owner opens it; an answered one leaves at once (console-api.md, Amendment
/// 2026-12-05 (8), "A permission answered or expired").
#[test]
fn an_expired_permission_stays_in_needs_you_until_the_owner_opens_it() {
    use crate::store::{Asked, ExpiredWhy, PermissionAsk};
    let world = world("permission-expired", Duration::from_secs(5));
    let activation =
        crate::store::journal_tests::running(&world.store, "flywheel", "topic:1", None);
    at(&world, 1_796_188_000_000);
    let ask = |input: &str| PermissionAsk {
        activation,
        tool: "Bash".to_string(),
        input: input.to_string(),
        removed: 0,
        reason: "The release needs the tag pushed.".to_string(),
        session: None,
        input_hash: input.to_string(),
    };
    let asked = |input: &str| match world.store.ask_permission(&ask(input), 600_000, 5).unwrap() {
        Asked::Waiting(request) => request,
        _ => panic!("over the limit"),
    };
    let expired = asked("git push origin v1.2");
    let answered = asked("git push origin v1.3");
    world
        .store
        .expire_permission(expired.id, ExpiredWhy::Timeout)
        .unwrap();
    world
        .store
        .answer_permission(answered.id, true, None, "owner")
        .unwrap();
    let root = expired.post.unwrap();
    let needs = |world: &World| {
        json_of(world, "/api/topics?state=open&needs=1")["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|topic| (topic["id"].as_i64().unwrap(), topic.clone()))
            .collect::<Vec<_>>()
    };
    let listed = needs(&world);
    assert_eq!(
        listed.len(),
        1,
        "the answered request's thread left: {listed:?}"
    );
    let (id, row) = &listed[0];
    assert_eq!(*id, root);
    assert_eq!(row["state"], "closed");
    assert_eq!(row["owes"], json!(["owner"]));
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], 1);
    let board = json_of(&world, "/api/needs-you");
    assert_eq!(ids(&board["topics"]), [root], "needs-you lists it too");
    assert_eq!(board["topics"][0]["owes"], "owner");
    let read = json_of(&world, &format!("/api/topics/{root}"));
    assert_eq!(read["posts"][0]["permission"]["state"], "expired");
    // Opening the thread reads its last post, the close: it leaves Needs you.
    world
        .store
        .mark_read(root, read["last_id"].as_i64().unwrap())
        .unwrap();
    assert!(needs(&world).is_empty());
    assert_eq!(json_of(&world, "/api/nav")["needs_you"], 0);
    assert!(ids(&json_of(&world, "/api/needs-you")["topics"]).is_empty());
    assert_eq!(
        json_of(&world, &format!("/api/topics/{root}"))["owes"],
        json!([])
    );
}

#[test]
fn an_open_question_to_the_owner_stays_in_needs_you_through_the_owners_replies() {
    let world = world("topics-owes", Duration::from_secs(5));
    let store = &world.store;
    let asked = store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            &question("Tier?"),
        ))
        .unwrap()
        .id;
    let listed = || ids(&json_of(&world, "/api/needs-you")["topics"]);
    assert_eq!(listed(), [asked]);
    let reply = |sender: &str| {
        store
            .new_post(&NewPost {
                addressee: None,
                reply_to: Some(asked),
                ..post(sender, "all", PostKind::Post, "More.")
            })
            .unwrap();
    };
    // The owner owes the answer through any number of replies, its own and
    // the role's.
    reply("owner");
    assert_eq!(listed(), [asked]);
    let mine = json_of(&world, "/api/topics");
    assert_eq!(mine["topics"][0]["owes"], json!(["owner"]));
    reply("surveyor");
    assert_eq!(listed(), [asked]);
    let mine = json_of(&world, "/api/topics");
    assert_eq!(mine["topics"][0]["owes"], json!(["owner"]));
    let summary = &json_of(&world, "/api/needs-you")["topics"][0];
    assert_eq!(
        (&summary["replies"], &summary["last"], &summary["label"]),
        (&json!(2), &json!("More."), &json!("yard"))
    );

    // A topic between roles is readable and listed only under `all=1`; a
    // post in no topic (a button press) and a post that does not exist are
    // not found.
    let between = store
        .new_post(&post("surveyor", "flywheel", PostKind::Post, "Between us."))
        .unwrap()
        .id;
    let report = store
        .action_post("owner", None, "Paused launching")
        .unwrap()
        .id;
    assert_eq!(
        status(&owner_get(&world, &format!("/api/topics/{between}"))),
        "200"
    );
    assert!(ids(&json_of(&world, "/api/topics?all=1")["topics"]).contains(&between));
    for id in [report.to_string(), "999".into(), "x".into()] {
        let path = format!("/api/topics/{id}");
        assert_eq!(status(&owner_get(&world, &path)), "404", "{path}");
    }
    assert!(ids(&json_of(&world, "/api/topics")["topics"]).contains(&asked));
    assert!(!ids(&json_of(&world, "/api/topics")["topics"]).contains(&between));
}

#[test]
fn the_archive_pages_through_45_closed_topics_newest_closed_first() {
    let world = world("topics-pages", Duration::from_secs(5));
    let store = &world.store;
    let mine = ticket(&world, "example/yard", "Mine", "", None);
    let mut roots = Vec::new();
    for n in 0..45 {
        let note = post("owner", "surveyor", PostKind::Post, &format!("Note {n}."));
        let note = match n % 3 {
            0 => about(note, mine),
            _ => note,
        };
        roots.push(store.new_post(&note).unwrap().id);
    }
    // Closed in the reverse order of writing: the first note closes last.
    for root in roots.iter().rev() {
        store.resolve_topic(*root, "yardd", None).unwrap();
    }
    let mut seen = Vec::new();
    let mut path = "/api/topics?state=closed".to_string();
    let mut pages = Vec::new();
    loop {
        let page = json_of(&world, &path);
        let got = ids(&page["topics"]);
        pages.push(got.len());
        seen.extend(got);
        match page["next_before"].as_i64() {
            Some(before) => path = format!("/api/topics?state=closed&before={before}"),
            None => break,
        }
    }
    assert_eq!(pages, [20, 20, 5]);
    assert_eq!(seen, roots);

    let filtered = |query: &str| ids(&json_of(&world, &format!("/api/topics?{query}"))["topics"]);
    let about_mine: Vec<i64> = roots.iter().copied().step_by(3).collect();
    assert_eq!(
        filtered(&format!("state=closed&role=surveyor&ticket={mine}")),
        about_mine
    );
    assert!(filtered("state=closed&role=flywheel").is_empty());
    assert!(filtered("state=closed&ticket=t-999").is_empty());
    assert!(filtered("state=closed&ticket=nonsense").is_empty());
    assert!(filtered("role=surveyor").is_empty());
    for query in ["state=shut", "state=closed&before=x"] {
        let answer = owner_get(&world, &format!("/api/topics?{query}"));
        assert_eq!(status(&answer), "400", "{query}");
    }
}

#[test]
fn the_role_filter_matches_any_member_of_a_topic_with_several_roles() {
    let world = world("topics-role-filter", Duration::from_secs(5));
    let store = &world.store;
    let root = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "Both."))
        .unwrap()
        .id;
    let reply = NewPost {
        kind: PostKind::Post,
        reply_to: Some(root),
        addressee: None,
        ..post("owner", "surveyor", PostKind::Post, "Add flywheel.")
    };
    store
        .new_post_tagged(&reply, &["flywheel".to_string()])
        .unwrap();
    let filtered =
        |role: &str| ids(&json_of(&world, &format!("/api/topics?role={role}"))["topics"]);
    assert_eq!(filtered("surveyor"), [root]);
    assert_eq!(filtered("flywheel"), [root]);
    assert!(filtered("switchyard").is_empty());
}

#[test]
fn the_role_filter_keeps_an_all_topic_for_the_roles_tagged_in() {
    let world = world("topics-role-filter-all", Duration::from_secs(5));
    let root = world
        .store
        .new_post_tagged(
            &post("owner", "all", PostKind::Post, "Everyone."),
            &["surveyor".to_string(), "flywheel".to_string()],
        )
        .unwrap()
        .id;
    let filtered =
        |role: &str| ids(&json_of(&world, &format!("/api/topics?role={role}"))["topics"]);
    assert_eq!(filtered("surveyor"), [root]);
    assert_eq!(filtered("flywheel"), [root]);
    assert!(filtered("switchyard").is_empty());
}

#[test]
fn a_round_alert_follows_the_round_that_is_starting() {
    let world = world("topics-rounds", Duration::from_secs(5));
    let t1 = ticket(&world, "example/yard", "Two rounds done", "", None);
    let t2 = ticket(&world, "example/yard", "Three rounds done", "", None);
    let t3 = ticket(&world, "example/yard", "Five rounds done", "", None);
    let t4 = ticket(
        &world,
        "example/yard",
        "Round 4 fix not yet verified",
        "",
        None,
    );
    to_fix(&world, t1, 2);
    to_fix(&world, t2, 3);
    to_fix(&world, t3, 5);
    // The fix of round 4 ran and its verify is next: no round is starting.
    to_fix(&world, t4, 3);
    append(
        &world,
        t4,
        &[Event::Fixed {
            job: JobId(4),
            commit: sha("f4"),
            round: 4,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        }],
    );
    // Round 4 starts: alert before its fix completes. Round 6 is stopped
    // until a role acknowledges.
    assert_eq!(
        round_alerts(&world),
        [
            (
                t2.to_string(),
                format!(
                    "{t2} is starting review round 4; round 6 waits for a role to acknowledge."
                )
            ),
            (
                t3.to_string(),
                format!("{t3} is stopped before review round 6 until a role acknowledges.")
            ),
        ]
    );
    append(
        &world,
        t3,
        &[Event::RoundsAcknowledged {
            by: "flywheel".to_string(),
        }],
    );
    assert_eq!(
        round_alerts(&world)[1].1,
        format!("{t3} is starting review round 6.")
    );
}

#[test]
fn alert_posts_are_those_of_the_last_24_hours() {
    let world = world("topics-window", Duration::from_secs(5));
    // 00:00 UTC is `day`. An alert from 23:00 is under 24 hours old at 02:00
    // the next day, though it is from the day before.
    let day = 1_796_169_600_000_i64;
    let hour = 3_600_000;
    // An alert to the owner is a topic root, listed with the topics; these
    // go to all, so they are history only.
    at(&world, day + hour);
    world
        .store
        .new_post(&post("flywheel", "all", PostKind::Alert, "Old."))
        .unwrap();
    at(&world, day + 23 * hour);
    world
        .store
        .new_post(&post("flywheel", "all", PostKind::Alert, "Recent."))
        .unwrap();
    // `Old.` is now 25 hours old.
    at(&world, day + 26 * hour);
    let needs = json_of(&world, "/api/needs-you");
    let texts: Vec<&str> = needs["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|alert| alert["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["Recent."]);
}

#[test]
fn a_note_unanswered_raises_no_alert() {
    // A role that has not replied is no alert: the owner tags or asks it
    // (console-api.md, The board, Needs you).
    let world = world("topics-note-all", Duration::from_secs(5));
    world
        .store
        .new_post(&post("owner", "flywheel", PostKind::Post, "For one."))
        .unwrap();
    world
        .store
        .new_post(&post("owner", "all", PostKind::Post, "For everyone."))
        .unwrap();
    at(&world, world.store.now().0 + 2 * 3_600_000);
    let needs = json_of(&world, "/api/needs-you");
    assert_eq!(needs["alerts"], json!([]), "{needs}");
}
