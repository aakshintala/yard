use super::*;
use yard::StoreConfig;

/// A world with two hosts: `lane-host`, in yardd, with one lane, and
/// `far-host`, through a worker, with one lane. `edit` changes the config
/// text further.
pub(super) fn two_hosts(name: &str, edit: impl FnOnce(String) -> String) -> World {
    let world = World::with(name, |text| {
        let text = text
            .replacen("lanes = 2\n", "lanes = 1\n", 1)
            .replacen(
                "\n[github]\n",
                "\n[hosts.far-host]\nlanes = 1\nci_released = 0\nbuilds = 1\nworker_token = \"keys/far.token\"\n\n[github]\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        edit(text)
    });
    world.pending_ci();
    world
}

/// The host a ticket's latest `placed` names.
pub(super) fn placed_on(world: &World, ticket: TicketId) -> Option<String> {
    let events = world.store.events(ticket).unwrap();
    yard::dispatcher::placed(&events).map(ToString::to_string)
}

/// parks.md P2: a host whose worker drops holds the tickets placed there in
/// one `host:<name>` condition, which `yard status` lists and which clears on
/// reconnect. It raises no alert of its own: worker.md's host alert is the
/// one (D-341-1).
#[test]
fn a_host_whose_worker_drops_holds_its_tickets_in_one_condition_alerted_once() {
    use yard::store::{PostFilter, PostKind};

    let mut world = two_hosts("host-wait", |text| {
        text + "\n[alerts]\nhost = \"switchyard\"\n"
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    world.tick();
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:far-host");
    assert_eq!(conditions[0]["role"], "switchyard");
    assert_eq!(conditions[0]["tickets"], json!([b.to_string()]));
    assert!(
        status
            .text
            .contains("wait: host:far-host\tswitchyard\t1 tickets"),
        "{}",
        status.text
    );

    let posts = |world: &World, kind| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(kind),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd")
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    world.clock.advance(Duration::from_secs(29 * 60));
    world.tick();
    assert_eq!(posts(&world, PostKind::Alert), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    world.tick();
    world.tick();
    let waits = |world: &World, kind| {
        posts(world, kind)
            .into_iter()
            .filter(|body| body.starts_with("Wait host:"))
            .collect::<Vec<_>>()
    };
    assert_eq!(waits(&world, PostKind::Alert), Vec::<String>::new());
    assert_eq!(
        world.ask(&["status"]).value["conditions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let _again = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    world.tick();
    assert_eq!(waits(&world, PostKind::Post), Vec::<String>::new());
    let status = world.ask(&["status"]).value;
    assert_eq!(status["conditions"], json!([]));
}

/// parks.md P2: a ticket placed on a host that dropped still waits for it
/// once its claim has lapsed, and a condition is opened for it by a sweep
/// that first sees the host gone long after the claim ended.
#[test]
fn a_host_down_counts_a_placed_ticket_whose_claim_has_lapsed() {
    let mut world = two_hosts("host-wait-lapsed", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    // Hours pass with no sweep: the lease ends, and the record still places
    // the ticket on the host.
    world.clock.advance(Duration::from_secs(5 * 60 * 60));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), []);
    world.tick();
    let status = world.ask(&["status"]);
    let hosts: Vec<_> = status.value["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|open| open["name"] == "host:far-host")
        .collect();
    assert_eq!(hosts.len(), 1, "{status:?}");
    assert_eq!(hosts[0]["tickets"], json!([b.to_string()]));
}

#[test]
fn a_ready_ticket_goes_to_the_connected_host_with_free_lanes() {
    let mut world = two_hosts("placement", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    // A tie goes to the first host in the config; then each host has one
    // lane, so the second ticket goes to the host with the lane free.
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);
    // Both lanes are taken: the third waits.
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, c), None);

    let status = world.ask(&["status"]).value;
    let hosts = status["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["name"], "lane-host");
    assert_eq!(hosts[0]["connected"], true);
    assert_eq!(hosts[0]["in_process"], true);
    assert_eq!(
        hosts[0]["lanes"],
        json!({"in_use": 1, "cap": 1, "waiting": 1, "released": 0, "at_merge": 0})
    );
    assert_eq!(hosts[1]["name"], "far-host");
    assert_eq!(hosts[1]["connected"], true);
    assert_eq!(hosts[1]["in_process"], false);
    assert_eq!(hosts[1]["down_since"], json!(null));
    assert_eq!(
        hosts[1]["lanes"],
        json!({"in_use": 1, "cap": 1, "waiting": 1, "released": 0, "at_merge": 0})
    );
    assert_eq!(hosts[1]["builds"], json!({"in_use": 0, "cap": 1}));
}

#[test]
fn a_ticket_pinned_to_a_full_host_waits_while_another_host_has_a_lane() {
    let mut world = two_hosts("pinned", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    // b was placed on far-host by an earlier pass.
    let payload = json!({"host": "far-host"});
    world.store.append_event(b, "placed", &payload).unwrap();
    // a can go anywhere: lane-host has two lanes free, far-host one.
    assert_eq!(world.tick(), [b, a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    // c, pinned to far-host, waits for its lane though lane-host has one.
    let c = world.ticket("c", TicketKind::Task);
    world.store.append_event(c, "placed", &payload).unwrap();
    assert_eq!(world.tick(), []);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-3"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run of a ticket pinned to a full host started");
    };
    assert!(
        refused.contains("all 1 lanes on far-host are taken"),
        "{refused}"
    );
    // Asked for another host, it is refused too: it is placed.
    let request = Request {
        command: Cli::try_parse_from([
            "yard",
            "--config",
            "c",
            "run",
            "t-3",
            "--host",
            "lane-host",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a pinned ticket ran on another host");
    };
    assert!(
        refused.contains("placed on far-host, not lane-host"),
        "{refused}"
    );
}

/// The error a request gets, or a panic when it succeeds.
pub(super) fn refused(world: &World, args: &[&str]) -> String {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => error.text,
        Response::Ok(output) => panic!("{args:?} was not refused: {}", output.text),
    }
}

/// A ticket of `example/widgets` whose text came from outside the team.
fn outside_ticket(world: &World, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let moved = yard::store::Moved {
        outside: true,
        ..Default::default()
    };
    world.store.new_ticket_moved(&new, &moved).unwrap().id
}

#[test]
fn host_label_marks_and_places_on_only_marked_host() {
    let mut world = two_hosts("host-label-only-marked", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let ticket = world.ticket("labelled", TicketKind::Task);
    world.ask(&["ticket", "label", "t-1", "host:far-host"]);
    world.tick();
    assert_eq!(
        world.store.ticket(ticket).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    assert_eq!(placed_on(&world, ticket).as_deref(), Some("far-host"));
}

/// identities.md section 3: a host label marks only when yard can vouch for
/// its setter and `yard ticket mark` would not refuse; it never replaces or
/// restores a mark.
#[test]
fn host_label_is_refused_with_a_reason_and_never_overrides_a_mark() {
    let mut world = two_hosts("host-label-refused", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let kept = world.ticket("kept", TicketKind::Task);
    let unknown = world.ticket("unknown", TicketKind::Task);
    let outside = outside_ticket(&world, "outside");
    let lanes = world.ticket("lane label", TicketKind::Task);
    let cleared = world.ticket("cleared", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    world.ask(&["ticket", "label", "t-1", "host:elsewhere"]);
    world.ask(&["ticket", "label", "t-1", "host:other"]);
    world.ask(&["ticket", "label", "t-2", "host:elsewhere"]);
    world.ask(&["ticket", "label", "t-3", "host:far-host"]);
    // No caller: the store cannot tell the setter from a lane.
    world.store.label(lanes, "host:far-host", false).unwrap();
    world.ask(&["ticket", "label", "t-5", "host:far-host"]);
    world.tick();
    world.ask(&["ticket", "mark", "t-5", "host", "--clear"]);
    world.tick();

    let mark = |world: &World, id| world.store.ticket(id).unwrap().host_mark;
    assert_eq!(mark(&world, kept).as_deref(), Some("far-host"));
    for (ticket, why) in [
        (unknown, "host elsewhere is not in yardd's [hosts]"),
        (outside, "came from outside the team"),
        (lanes, "no role, admin or import is recorded"),
    ] {
        assert_eq!(mark(&world, ticket), None, "{ticket}");
        let show = world.ask(&["ticket", "show", &ticket.to_string()]).text;
        assert!(
            show.contains("\nhost label: not marked: ") && show.contains(why),
            "{show}"
        );
    }
    assert_eq!(mark(&world, cleared), None);

    world.ask(&["ticket", "label", "t-2", "host:far-host"]);
    world.tick();
    assert_eq!(mark(&world, unknown), None);
    let show = world.ask(&["ticket", "show", "t-2"]).text;
    assert!(show.contains("more than one host label"), "{show}");
}

/// identities.md section 3, ticket 12: a host whose worker sets
/// `only_marked` is offered only tickets marked for it whose text came from
/// inside the team, by the dispatcher and by `yard run --host` alike.
#[test]
fn a_host_that_takes_only_marked_tickets_is_offered_only_inside_tickets_marked_for_it() {
    // lane-host runs through a worker that is not connected; far-host's
    // worker takes only marked tickets.
    let mut world = two_hosts("only-marked", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let unmarked = world.ticket("unmarked", TicketKind::Task);
    let outside = outside_ticket(&world, "outside");
    let marked = world.ticket("marked", TicketKind::Task);
    // The command refuses to mark an outside ticket for this host; the mark
    // is set under it, as for a ticket that became outside after its mark.
    let error = refused(&world, &["ticket", "mark", "t-2", "host:far-host"]);
    assert!(
        error.contains("t-2's text came from outside the team"),
        "{error}"
    );
    world
        .store
        .set_host_mark(outside, Some("far-host"), "surveyor")
        .unwrap();
    world.ask(&["ticket", "mark", "t-3", "host:far-host"]);

    assert_eq!(world.tick(), [marked]);
    assert_eq!(placed_on(&world, marked).as_deref(), Some("far-host"));
    assert_eq!(placed_on(&world, unmarked), None);
    assert_eq!(placed_on(&world, outside), None);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([
            {"ticket": "t-1", "repo": "example/widgets",
             "why": "every connected host that lists example/widgets takes only tickets marked for it"},
            {"ticket": "t-2", "repo": "example/widgets",
             "why": "held for host far-host: far-host takes only marked tickets, and t-2's text came from outside the team"},
        ])
    );
    let show = world.ask(&["ticket", "show", "t-2"]);
    assert!(
        show.text.contains("\nmarked: host:far-host")
            && show
                .text
                .contains("\nunplaced: held for host far-host: far-host takes only"),
        "{}",
        show.text
    );

    // An explicit run on the host is held to the same rules, and writes nothing.
    let error = refused(&world, &["run", "t-1", "--host", "far-host"]);
    assert!(
        error.contains("far-host takes only tickets marked host:far-host"),
        "{error}"
    );
    let error = refused(&world, &["run", "t-2", "--host", "far-host"]);
    assert!(error.contains("came from outside the team"), "{error}");
    // So is a claim as the host's holder.
    let error = refused(
        &world,
        &[
            "claim",
            "t-1",
            "--holder",
            "run@far-host",
            "--lease-secs",
            "60",
        ],
    );
    assert!(
        error.contains("t-1 not claimed: far-host takes only"),
        "{error}"
    );
    for ticket in [unmarked, outside] {
        assert_eq!(placed_on(&world, ticket), None);
        assert!(
            world
                .store
                .held_by("run@far-host")
                .unwrap()
                .iter()
                .all(|id| *id != ticket)
        );
    }
}

/// identities.md section 3, ticket 12: a ticket marked for a host runs on
/// no other, and while its host cannot take it the reason is shown.
#[test]
fn a_ticket_marked_for_a_host_runs_on_no_other_and_says_why_it_waits() {
    let mut world = two_hosts("marked-elsewhere", |text| text);
    let a = world.ticket("a", TicketKind::Task);
    // far-host's worker is not connected: the mark is taken, and the ticket
    // is held for its host, not run on lane-host, which has a lane free.
    let marked = world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(marked.value["name"], "ticket.marked");
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": "held for host far-host: down"}])
    );
    assert!(
        status
            .text
            .contains("unplaced: t-1 (example/widgets): held for host far-host: down"),
        "{}",
        status.text
    );
    let error = refused(&world, &["run", "t-1", "--host", "lane-host"]);
    assert!(
        error.contains("t-1 is marked for host far-host, not lane-host"),
        "{error}"
    );
    let error = refused(&world, &["run", "t-1"]);
    assert!(error.contains("marked for host far-host"), "{error}");
    let error = refused(
        &world,
        &[
            "claim",
            "t-1",
            "--holder",
            "run@lane-host",
            "--lease-secs",
            "60",
        ],
    );
    assert!(
        error.contains("marked for host far-host, not lane-host"),
        "{error}"
    );
    let error = refused(
        &world,
        &["claim", "t-1", "--holder", "someone", "--lease-secs", "60"],
    );
    assert!(error.contains("claimed only as run@far-host"), "{error}");
    assert_eq!(placed_on(&world, a), None);

    // Its host back, it runs there.
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("far-host"));
}

/// identities.md section 3, D-162-1: a ticket marked for a host that
/// `yard host forget` took it from, and unparked, runs on no other host; and
/// a marked ticket that holds a claim says why it waits as a ready one does.
#[test]
fn a_forgotten_marked_ticket_runs_on_no_other_host_and_a_held_one_says_why_it_waits() {
    let mut world = two_hosts("mark-forgotten", |text| text);
    let far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [a]);

    // Its host drops: the ticket holds a claim, so it is no ready ticket,
    // and still says why it does not run.
    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    world.tick();
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": "held for host far-host: down"}])
    );
    drop(far);

    // `host forget` parks it host_lost and drops the claim; unparked, it is
    // judged where it would run now, the service host, and refused there.
    park(&world, a, "host_lost");
    world.store.release_claim(a, "run@far-host").unwrap();
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    let mut medians = yard::dispatcher::Medians::new();
    let admitted = yard::dispatcher::admit(
        &world.store,
        world.config(),
        &*world.lanes,
        &world.shared,
        a,
        None,
        &mut medians,
    )
    .unwrap();
    let why = admitted.unwrap_err();
    assert!(
        why.contains("t-1 is marked for host far-host, not lane-host"),
        "{why}"
    );
}

/// identities.md section 3, D-162-2: a host that turns `only_marked` drains
/// the unmarked ticket it holds and takes no new unmarked one; a ticket whose
/// mark was set and cleared after its claim is not drained.
#[test]
fn a_host_that_turns_only_marked_drains_what_it_holds_and_takes_nothing_new() {
    let world = two_hosts("mark-drain", |text| text);
    let far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    let lease = std::time::Duration::from_secs(600);
    world.store.claim(a, "run@far-host", lease).unwrap();
    world.store.claim(c, "run@far-host", lease).unwrap();
    // Its worker reports `only_marked` after the claims.
    world
        .shared
        .workers
        .remove(&world.shared.workers.get("far-host").unwrap());
    drop(far);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    world.ask(&["ticket", "mark", "t-3", "host:far-host"]);
    world.ask(&["ticket", "mark", "t-3", "host", "--clear"]);

    let admit = |ticket| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::admit(
            &world.store,
            world.config(),
            &*world.lanes,
            &world.shared,
            ticket,
            Some("far-host"),
            &mut medians,
        )
        .unwrap()
    };
    assert_eq!(admit(a), Ok("far-host".to_string()));
    let why = admit(b).unwrap_err();
    assert!(why.contains("far-host takes only tickets marked"), "{why}");
    let why = admit(c).unwrap_err();
    assert!(why.contains("far-host takes only tickets marked"), "{why}");
}

/// identities.md section 3, D-162-1: a marked ticket that keeps its claim
/// through a park, unparked while its host's lanes are full, says it is held
/// for the host.
#[test]
fn a_held_marked_ticket_waiting_for_a_lane_says_it_is_held_for_its_host() {
    let mut world = two_hosts("mark-waiting", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    world.ask(&["ticket", "mark", "t-2", "host:far-host"]);
    assert_eq!(world.tick(), [a]);
    // a parks and frees far-host's one lane for b; unparked, it waits.
    park(&world, a, "job_failed");
    assert_eq!(world.tick(), [b]);
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    // b's pass goes on; a's is refused for want of a lane.
    assert_eq!(world.tick(), [b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [a, b]);

    let status = world.ask(&["status"]);
    let unplaced = status.value["unplaced"].as_array().unwrap();
    assert_eq!(unplaced.len(), 1, "{unplaced:?}");
    assert_eq!(unplaced[0]["ticket"], "t-1");
    let why = unplaced[0]["why"].as_str().unwrap();
    assert!(why.starts_with("held for host far-host: "), "{why}");
    assert!(why.contains("far-host"), "{why}");
}

/// identities.md section 3, D-162-1: the mark is read when the claim is
/// written. A mark cleared after admission lets nothing through to a host
/// that takes only marked tickets.
#[test]
fn a_mark_cleared_after_admission_is_seen_at_the_claim() {
    let world = two_hosts("mark-cleared", |text| text);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    let mut medians = yard::dispatcher::Medians::new();
    let admitted = yard::dispatcher::admit(
        &world.store,
        world.config(),
        &*world.lanes,
        &world.shared,
        a,
        Some("far-host"),
        &mut medians,
    )
    .unwrap();
    assert_eq!(admitted, Ok("far-host".to_string()));

    world.ask(&["ticket", "mark", "t-1", "host", "--clear"]);

    // The conductor's store, as `LiveLanes::pass` opens it.
    let conductor = Store::open_configured(world.config(), world.clock.clone())
        .unwrap()
        .with_only_marked(yard::dispatcher::only_marked_hosts(
            world.config(),
            &world.shared,
        ));
    let error = conductor
        .claim(a, "run@far-host", std::time::Duration::from_secs(60))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("t-1 not claimed: far-host takes only tickets marked"),
        "{error}"
    );
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());
}

/// identities.md section 3, D-162-1: `yard ticket mark` refuses a mark that
/// could never be placed, replaces a mark, and `host --clear` removes it.
#[test]
fn ticket_mark_refuses_a_mark_no_host_would_take_and_replaces_or_clears() {
    let world = two_hosts("mark-command", |text| text);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/other"], None, true);
    let a = world.ticket("a", TicketKind::Task);
    let _outside = outside_ticket(&world, "outside");
    let events = || world.store.events(a).unwrap().len();
    let before = events();
    for (args, why) in [
        (
            &["ticket", "mark", "t-1", "host:nowhere"][..],
            "host nowhere is not in yardd's [hosts]",
        ),
        (
            &["ticket", "mark", "t-1", "host:far-host"],
            "far-host does not list example/widgets",
        ),
        (
            &["ticket", "mark", "t-1", "far-host"],
            "far-host is not a mark: give host:<name>",
        ),
        (&["ticket", "mark", "t-1", "host:"], "is not a mark"),
        (
            &["ticket", "mark", "t-1", "host:lane-host", "--clear"],
            "give `host --clear`",
        ),
    ] {
        let error = refused(&world, args);
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert_eq!(events(), before);
    assert_eq!(world.store.ticket(a).unwrap().host_mark, None);

    // An outside ticket marked for a host that takes any ticket is fine.
    world.ask(&["ticket", "mark", "t-2", "host:lane-host"]);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let show = world.ask(&["ticket", "show", "t-1"]);
    assert_eq!(show.value["host_mark"], "lane-host");
    // A second mark replaces the first; a clear removes it.
    world
        .shared
        .workers
        .remove(&world.shared.workers.get("far-host").unwrap());
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    let cleared = world.ask(&["ticket", "mark", "t-1", "host", "--clear"]);
    assert!(
        cleared.text.contains("host mark cleared"),
        "{}",
        cleared.text
    );
    assert_eq!(world.store.ticket(a).unwrap().host_mark, None);
}

/// contracts.md, host marks: `yard ticket new --host <name>` files the
/// ticket with its `host:` mark in the same transaction, and refuses, filing
/// nothing, what `yard ticket mark` refuses: a host not in `[hosts]`, a host
/// that does not list the repo, and an `outside` ticket for a host that
/// takes only marked tickets.
#[test]
fn ticket_new_with_a_host_files_it_marked_or_files_nothing() {
    let world = two_hosts("new-host", |text| text);
    fn new(host: &str) -> Vec<&str> {
        let args = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            "T",
        ];
        [&args[..], &["--internal", "--host", host]].concat()
    }
    let filed = || world.store.list_tickets().unwrap().len();

    // A host not in [hosts], by its bare name in either form.
    let error = refused(&world, &new("no-such-host"));
    assert!(
        error.contains("host no-such-host is not in yardd's [hosts]"),
        "{error}"
    );
    let error = refused(&world, &new("host:no-such-host"));
    assert!(
        error.contains("host no-such-host is not in yardd's [hosts]"),
        "{error}"
    );
    assert_eq!(filed(), 0);

    // A host whose worker does not list the repo.
    let far = fake_worker_with(&world.shared, "far-host", &["example/other"], None, false);
    let error = refused(&world, &new("far-host"));
    assert!(
        error.contains("far-host does not list example/widgets"),
        "{error}"
    );
    assert_eq!(filed(), 0);
    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    drop(far);

    // A host that takes only marked tickets is marked for an inside ticket.
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let made = world.ask(&new("far-host"));
    assert_eq!(made.value["host_mark"], "far-host", "{}", made.value);
    let id: TicketId = serde_json::from_value(made.value["id"].clone()).unwrap();
    assert_eq!(
        world.store.ticket(id).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    // The `host:<name>` form files the same mark.
    let made = world.ask(&new("host:far-host"));
    assert_eq!(made.value["host_mark"], "far-host", "{}", made.value);
    let id: TicketId = serde_json::from_value(made.value["id"].clone()).unwrap();
    assert_eq!(
        world.store.ticket(id).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    let events = world.store.events(id).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.name == "ticket.marked" && event.payload["host"] == "far-host"),
        "{events:?}"
    );

    // A filed ticket is outside only by an import or an issue edit; a
    // trigger stands in for one, so the ticket is outside as it is filed.
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER outside_at_filing AFTER UPDATE OF outside ON tickets
         WHEN NEW.outside = 0
         BEGIN UPDATE tickets SET outside = 1 WHERE id = NEW.id; END;",
    )
    .unwrap();
    let error = refused(&world, &new("far-host"));
    assert!(
        error.contains("far-host takes only marked tickets")
            && error.contains("text came from outside the team"),
        "{error}"
    );
    // The two filed so far: the `host:far-host` one and the one before it.
    assert_eq!(filed(), 2);
    // In-process hosts never take only marked tickets: the outside ticket is
    // filed and marked for lane-host.
    let made = world.ask(&new("lane-host"));
    assert_eq!(made.value["host_mark"], "lane-host", "{}", made.value);
    assert_eq!(filed(), 3);
}

/// The mark is committed with the filing, not after it: when setting the
/// mark fails, the ticket is not left filed and unmarked for another host
/// to claim.
#[test]
fn ticket_new_with_a_host_leaves_no_unmarked_ticket_when_the_mark_fails() {
    let world = two_hosts("new-host-atomic", |text| text);
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER mark_fails BEFORE UPDATE OF host_mark ON tickets
         WHEN NEW.host_mark IS NOT NULL
         BEGIN SELECT RAISE(ABORT, 'mark refused'); END;",
    )
    .unwrap();
    let args = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--internal",
        "--host",
        "lane-host",
    ];
    let before = world.store.list_tickets().unwrap().len();
    let error = refused(&world, &args);
    assert!(error.contains("mark refused"), "{error}");
    assert_eq!(world.store.list_tickets().unwrap().len(), before);
}

/// A close requested on an unplaced ticket runs even where no host would be
/// offered the ticket's work.
#[test]
fn a_close_requested_on_an_unmarked_ticket_closes_when_every_host_takes_only_marked() {
    let mut world = two_hosts("only-marked-close", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let unmarked = world.ticket("unmarked", TicketKind::Task);
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);
    world.tick();
    assert_eq!(world.last_event(unmarked), "after_merge.done");
}

/// D-857-1, at the command: `yard job stop` on a job of a host whose worker
/// is gone reaches the lease check although the host's worktree cannot be
/// read. Within the lease it is refused naming when the lease ends; past it
/// the job ends in the store as lost.
#[test]
fn a_job_stop_on_a_disconnected_host_follows_its_lease() {
    let world = two_hosts("stop-down-host", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    world.shared.workers.note_capacity("far-host", None, true);
    *world.lanes.host_down.lock().unwrap() = Some("far-host".to_string());
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "far-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let args = ["job", "stop", "t-1", "--why", "stuck"];
    let state = || {
        let rows = world.store.jobs(a).unwrap();
        rows.into_iter().find(|row| row.id == job.id).unwrap()
    };

    let refused = refusal(ask_as(&world, &args, own(), None));
    assert!(refused.contains("its lease ends at"), "{refused}");
    assert_eq!(state().state, None);

    let end = yard::service::hosts::lease_end(world.config(), &world.shared, "far-host");
    world.clock.step(Timestamp(end));
    let stopped = world.ask(&args);
    assert!(
        stopped.text.contains("its lease ended at"),
        "{}",
        stopped.text
    );
    assert_eq!(state().state, Some(JobState::Failed));
}

/// The id of the open alert that far-host is down.
fn far_host_alert(world: &World) -> Option<i64> {
    let alert = world.store.open_alert("host far-host").unwrap()?;
    Some(alert.id)
}

/// D-1471-1: a refused worker's host is down although no ticket is placed on
/// it or waits for it, and is alerted once after `host_alert_secs`.
#[test]
fn a_refused_host_with_no_placed_ticket_is_alerted_once() {
    let world = two_hosts("host-refused-idle", |text| text);
    let workers = &world.shared.workers;
    workers.note_sent(
        "far-host",
        yard::ports::job_runner::remote::WorkerSent {
            refused: Some("another build".to_string()),
            ..Default::default()
        },
    );
    let started = workers.started();
    let limit = world.config().service.host_alert_secs as i64 * 1000;
    let look = |now| {
        yard::service::hosts::alert_down(&world.store, world.config(), &world.shared, now);
    };

    look(started + limit - 1);
    assert_eq!(far_host_alert(&world), None);
    look(started + limit);
    let first = far_host_alert(&world);
    assert!(first.is_some(), "the host is not alerted");
    look(started + limit + 60_000);
    assert_eq!(far_host_alert(&world), first);
}

/// D-1471-1: a ticket that waits on a host counts for its down alert though
/// it is not placed there and the worker has not connected since `yardd`
/// started.
#[test]
fn a_ticket_waiting_on_a_host_it_is_not_placed_on_counts_for_its_down_alert() {
    use yard::store::{Reason, Waiting};

    let mut world = two_hosts("host-waited-on", |text| text);
    // The run of `yardd` ticks, so its waits are recorded.
    world.store.start_yardd_run().unwrap();
    world.tick();
    let started = world.shared.workers.started();
    let limit = world.config().service.host_alert_secs as i64 * 1000;
    let ticket = world.ticket("a", TicketKind::Task);
    let look = |world: &World| {
        yard::service::hosts::alert_down(
            &world.store,
            world.config(),
            &world.shared,
            started + limit,
        );
    };
    look(&world);
    assert_eq!(far_host_alert(&world), None);

    let waiting = Waiting::new(Reason::Host).on("far-host");
    assert!(world.store.wait_set(ticket, &waiting).unwrap());
    look(&world);
    assert!(far_host_alert(&world).is_some());
}

/// t-1471: a ticket that waits on a host it is not placed on, as for a host
/// check, is among the tickets of that host's condition.
#[test]
fn a_ticket_waiting_on_a_host_it_is_not_placed_on_is_in_its_condition() {
    use yard::store::{Reason, Waiting};

    let mut world = two_hosts("host-waited-on-condition", |text| text);
    world.store.start_yardd_run().unwrap();
    // The one lane of the one connected host is taken, so `b` is not placed.
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a]);
    let waiting = Waiting::new(Reason::Host).on("far-host");
    assert!(world.store.wait_set(b, &waiting).unwrap());

    world.tick();

    let status = world.ask(&["status"]).value;
    let conditions = status["conditions"].as_array().unwrap();
    let far = conditions
        .iter()
        .find(|open| open["name"] == "host:far-host")
        .unwrap_or_else(|| panic!("no condition: {conditions:?}"));
    assert_eq!(far["tickets"], json!([b.to_string()]));
}

/// Two hosts, with a host check of `app/` on `far-host` that the tickets'
/// diff calls for, and a role that `yardd` starts for an `environment` park.
fn checked_on_far_host(name: &str) -> World {
    let (_, tables) = coordinator_role(name);
    let tables = tables.replace("[roles.coordinator]", "[roles.switchyard]");
    let world = two_hosts(name, |text| {
        let check = "\nhost_checks = [{ name = \"macos\", host = \"far-host\", \
                     paths = [\"app/**\"], command = \"true\" }]\ndeep_paths = [";
        assert!(text.contains("\ndeep_paths = ["));
        assert!(text.contains("\nevery_hours = 4\n"));
        // No role run but a park's: no status note and no improvement run.
        text.replacen("\ndeep_paths = [", check, 1).replacen(
            "\nevery_hours = 4\n",
            "\nevery_hours = 0\n",
            1,
        ) + &tables
            + "improve_every_hours = 0\nparks = [\"environment\"]\n"
    });
    let git = world.lanes.git.lock().unwrap();
    git.set_changed_paths(&["app/View.swift"]);
    drop(git);
    world.store.start_yardd_run().unwrap();
    world
}

/// The worker of `far-host` dials in and is refused for its build.
fn refuse_far_host(world: &World) {
    world.shared.workers.note_sent(
        "far-host",
        yard::ports::job_runner::remote::WorkerSent {
            refused: Some("another build".to_string()),
            ..Default::default()
        },
    );
}

/// `yardd` stops and starts: a new dispatcher and nothing kept in memory.
fn restart(world: &mut World) {
    world.shared = Arc::new(Shared::new(1));
    world.dispatcher = Dispatcher::new(
        world.config().clone(),
        world.clock.clone(),
        world.lanes.clone(),
        world.shared.clone(),
    )
    .unwrap();
    world.store.start_yardd_run().unwrap();
}

/// Tick `yardd` past its wait three times.
fn tick_on(world: &mut World) {
    for _ in 0..3 {
        world.tick();
        world.clock.advance(WAIT);
    }
}

fn builds_in_use(world: &World) -> [usize; 2] {
    ["lane-host", "far-host"].map(|host| world.shared.slots(host).in_use())
}

/// How many activations of any role `yardd` has queued or started.
fn role_runs(world: &World) -> usize {
    world.store.activations(None, None).unwrap().len()
}

fn has_event(world: &World, ticket: TicketId, name: &str) -> bool {
    let events = world.store.events(ticket).unwrap();
    events.iter().any(|event| event.name == name)
}

/// The ticket waits in far-host's condition, holds no build slot on either
/// host, has not parked and has started no role.
fn assert_waits_on_far_host(world: &World, ticket: TicketId) {
    let status = world.ask(&["status"]).value;
    let conditions = status["conditions"].as_array().unwrap();
    let far = conditions
        .iter()
        .find(|open| open["name"] == "host:far-host")
        .unwrap_or_else(|| panic!("no condition: {conditions:?}"));
    assert_eq!(far["tickets"], json!([ticket.to_string()]));
    assert_eq!(builds_in_use(world), [0, 0], "a build slot is held");
    assert!(!has_event(world, ticket, "parked"));
    assert_eq!(role_runs(world), 0, "a role was started");
}

/// t-1471: under `yardd`'s dispatcher, a ticket whose host check's host is
/// refused waits in the host's condition, holds no build slot and starts no
/// role, before and after a restart, and goes on once the host is accepted.
#[test]
fn a_ticket_waiting_on_a_refused_host_starts_no_role_and_holds_no_slot() {
    let mut world = checked_on_far_host("host-check-refused");
    refuse_far_host(&world);
    let ticket = world.ticket("a", TicketKind::Task);
    tick_on(&mut world);
    assert_waits_on_far_host(&world, ticket);

    restart(&mut world);
    refuse_far_host(&world);
    tick_on(&mut world);
    assert_waits_on_far_host(&world, ticket);
    assert_eq!(world.lanes.far_checks.load(Ordering::SeqCst), 0);

    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    tick_on(&mut world);
    assert_eq!(world.lanes.far_checks.load(Ordering::SeqCst), 1);
    let status = world.ask(&["status"]).value;
    assert_eq!(status["conditions"], json!([]));
    assert!(!has_event(&world, ticket, "parked"));
    assert_eq!(role_runs(&world), 0);
    world.pr_green_at_pushed_head();
    tick_on(&mut world);
    assert!(has_event(&world, ticket, "merge.done"));
}

/// t-1471: what the test above says does not happen is seen when it does: a
/// host lost twice while its check ran holds the check's build slot there,
/// and the park starts the role that takes it.
#[test]
fn a_host_check_that_loses_its_connected_host_twice_parks_and_starts_the_role() {
    let mut world = checked_on_far_host("host-check-lost");
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    world.lanes.far_losses.store(2, Ordering::SeqCst);
    let ticket = world.ticket("a", TicketKind::Task);
    world.tick();
    assert!(has_event(&world, ticket, "host_check.lost"));
    assert!(!has_event(&world, ticket, "parked"));
    assert_eq!(builds_in_use(&world), [0, 1]);
    assert_eq!(role_runs(&world), 0);

    world.clock.advance(WAIT);
    tick_on(&mut world);
    assert!(has_event(&world, ticket, "parked"));
    // A run whose start fails here is tried again, so there may be more.
    assert!(role_runs(&world) > 0);
}

/// identities.md section 3, D-2903-1: a lane's own token marks nothing
/// through a label. `on` refuses the label; `warn` adds it and says why it
/// does not mark.
#[test]
fn a_lane_tokens_host_label_never_marks() {
    for enforce in ["warn", "on"] {
        let mut world = enforcing(&format!("lane-host-label-{enforce}"), enforce);
        let id = world.ticket("a", TicketKind::Task);
        let lane = lane_token(&world, id);
        let label = ["ticket", "label", "t-1", "host:far-host"];
        let answer = ask_as(&world, &label, own() + 3, Some(&lane));
        if enforce == "on" {
            assert!(refusal(answer).contains("may not set a ticket's labels"));
        } else {
            assert!(matches!(answer, Response::Ok { .. }), "{answer:?}");
        }
        world.tick();

        assert_eq!(world.store.ticket(id).unwrap().host_mark, None);
        let show = world.ask(&["ticket", "show", "t-1"]).text;
        assert_eq!(
            show.contains("no role, admin or import is recorded as setting host:far-host"),
            enforce == "warn",
            "{show}"
        );
    }
}

/// Here yardd is built as it ships, without `cfg(test)`, so this sees the
/// switch that keeps renting off (machines.md section 7).
#[test]
fn renting_commands_say_it_is_not_ready_in_the_shipped_yardd() {
    let world = two_hosts("rent-off", |text| text);
    for verb in ["rent", "sleep", "delete"] {
        let args = ["yard", "--config", "c", "host", verb, "far-host"];
        let request = Request {
            command: Cli::try_parse_from(args).unwrap().command,
            stdin: String::new(),
            token: None,
        };
        match world.server().answer(&request) {
            Response::Error(error) => assert_eq!(
                error.to_string(),
                "Renting machines isn't ready yet",
                "{verb}"
            ),
            other => panic!("{verb}: {other:?}"),
        }
    }
}
