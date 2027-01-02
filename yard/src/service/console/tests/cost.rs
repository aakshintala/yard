//! Whole GET requests, on the router's exhaustive inventory, at 1x and 10x history.
//! Keep live work, pages and cursors fixed; never call an individual read helper.

use super::super::get::Route;
use super::*;
use crate::StoreConfig;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::testing::{Taken, count_operation, execute, ticket};
use crate::store::{NewPost, NewWork, PostKind};
use crate::testing::history_cost::{Axis, EXCEPTIONS, compare};

#[test]
fn system_cost_ignores_closed_ticket_history() {
    use crate::store::testing::count_work;
    fn work(closed: usize) -> ((usize, usize), Value) {
        let world = world(&format!("system-cost-{closed}"), Duration::from_secs(5));
        ticket(&world.store, "open", &[]);
        for n in 0..closed {
            let id = ticket(&world.store, &format!("old {n}"), &[]).id;
            world.store.close_ticket(id).unwrap();
        }
        let console = Console {
            config: world.live.clone(),
            clock: world.clock.clone(),
            shared: world.shared.clone(),
            lanes: world.lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        let config = console.config.get();
        let mut store = Store::open_configured(&config, console.clock.clone()).unwrap();
        let counted = count_work(&mut store);
        let result = console.system_from_store(config, store).unwrap();
        (counted.taken(), result)
    }

    let ((selects, steps), small) = work(40);
    let ((big_selects, big_steps), big) = work(400);
    assert_eq!(selects, big_selects, "system statements");
    assert!(
        big_steps * 5 <= steps.max(1) * 6,
        "system SQL steps: {steps}k versus {big_steps}k"
    );
    for field in ["merging", "phases", "stopped", "stuck", "waiting"] {
        assert_eq!(small[field], big[field], "system {field}");
    }
}

#[derive(Clone, Copy)]
struct History {
    closed: usize,
    events: usize,
    session: usize,
    jobs: usize,
}
const SMALL: History = History {
    closed: 50,
    events: 20,
    session: 40,
    jobs: 40,
};
const AXES: [Axis; 4] = [
    Axis::ClosedTickets,
    Axis::TicketEvents,
    Axis::SessionEvents,
    Axis::EndedJobs,
];

struct Fixture {
    world: World,
    console: Console,
    ticket: TicketId,
    session: i64,
    topic: i64,
    paged: i64,
    file: i64,
    live_file: i64,
    /// The body of the last request measured.
    answer: Vec<u8>,
}

impl Fixture {
    fn new(name: &str, history: History) -> Self {
        let world = world_with(name, Duration::from_secs(5), Some("http://localhost:7878"));
        let store = &world.store;
        reader(&world);
        let live = ticket(store, "zebra live", &[]).id;
        let old = ticket(store, "old jobs", &[]).id;
        let run = store.start_run(live, &world.config.service.host).unwrap();
        let job = store.new_job(run, live, JobKind::Build).unwrap();
        store
            .set_job_host(job.id, &world.config.service.host)
            .unwrap();
        store.set_job_handle(job.id, "running").unwrap();
        world.shared.lock().running.insert(live);
        let mut events: Vec<Value> = (0..history.session)
            .map(|_| json!({"kind":"said", "at":1, "text":"quiet history"}))
            .collect();
        events.push(json!({"kind":"said", "at":1, "text":"zebra current"}));
        store.log_append(&job.key, 0, &events).unwrap();
        let session = store.session_run(&job.key).unwrap().unwrap().id;
        // Grow only the prefix. All stores have precisely the same one event
        // after -1, so an after filter applied in Rust cannot hide a whole load.
        execute(
            store,
            "UPDATE session_events SET n = n - 1000 WHERE run = ?1 AND n < ?2",
            rusqlite::params![session, history.session as i64],
        );
        execute(
            store,
            "UPDATE session_events SET n = 0 WHERE run = ?1 AND n = ?2",
            rusqlite::params![session, history.session as i64],
        );
        for n in 0..history.events {
            store
                .append_event(live, "ticket.edited", &json!({"revision":n}))
                .unwrap();
        }
        // A role's closes: Activity returns a row for each of the owner's, so
        // those would grow the answer and not only the history.
        for n in 0..history.closed {
            let id = ticket(store, &format!("quiet closed {n}"), &[]).id;
            store
                .append_event(
                    id,
                    "close.requested",
                    &json!({"reason":"done", "by":"flywheel"}),
                )
                .unwrap();
            store.close_ticket(id).unwrap();
        }
        let ended = store.start_run(old, &world.config.service.host).unwrap();
        for _ in 0..history.jobs {
            let job = store.new_job(ended, old, JobKind::Check).unwrap();
            store
                .set_job_host(job.id, &world.config.service.host)
                .unwrap();
            store
                .finish_job(job.id, JobState::Succeeded, "", None)
                .unwrap();
        }
        store.end_run(ended, "merged").unwrap();
        store
            .append_event(
                old,
                "close.requested",
                &json!({"reason":"done", "by":"flywheel"}),
            )
            .unwrap();
        store.close_ticket(old).unwrap();
        store
            .open_work(&NewWork {
                slug: "cost".into(),
                name: "Cost".into(),
                scope: "cost tests".into(),
                keeper: None,
                by: "surveyor".into(),
            })
            .unwrap();
        for n in 0..25 {
            let root = store
                .new_post(&NewPost {
                    sender: "owner".into(),
                    addressee: Some("flywheel".into()),
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: None,
                    body: format!("settled thread {n}"),
                })
                .unwrap()
                .id;
            store.resolve_topic(root, "yardd", None).unwrap();
        }
        let mut topic = 0;
        for n in 0..25 {
            topic = store
                .new_post(&NewPost {
                    sender: "owner".into(),
                    addressee: Some("flywheel".into()),
                    kind: PostKind::Post,
                    ticket: Some(live),
                    reply_to: None,
                    body: format!("zebra thread {n}"),
                })
                .unwrap()
                .id;
        }
        let paged = store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "with a page".into(),
            })
            .unwrap();
        let page = crate::store::FilledPage {
            json: json!({"v": 1, "title": "Cost", "parts": []}),
            text: "Cost".into(),
        };
        store.put_page(&paged, &page).unwrap();
        let paged = paged.id;
        store
            .set_picture(
                "owner",
                &crate::store::picture_samples::png(64, 64),
                "owner",
            )
            .unwrap();
        let file = store
            .add_file(
                "cost.txt",
                b"cost fixture",
                "owner",
                &world.config.file_limits(),
            )
            .unwrap()
            .id;
        // It names no query, so its fill runs none.
        let live_file = store
            .add_file(
                "cost.html",
                br#"<script type="application/json" id="yard-queries">{}</script>"#,
                "flywheel",
                &world.config.file_limits(),
            )
            .unwrap()
            .id;
        // A page with written figures alone: its fill runs no query.
        store
            .put_live_page("cost", r#"{"v":1,"title":"Cost","parts":[]}"#, "flywheel")
            .unwrap();
        let mut config = world.config.clone();
        config.console.as_mut().unwrap().app_ids = vec!["TEST.example.yard".into()];
        config.repos.get_mut("example/widgets").unwrap().report =
            Some(crate::config::ReportSetting {
                owner: "flywheel".into(),
                title: "Cost fixture".into(),
            });
        super::skills::keep_pack(&mut config);
        store.write_report("example/widgets", "flywheel", &json!({"verdict":{"state":"holds","line":"fixture"},"path":[],"findings":[],"detail":[]})).unwrap();
        let console = Console {
            config: config.into(),
            clock: world.clock.clone(),
            shared: world.shared.clone(),
            lanes: world.lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        // Prime only service startup, never the measured handlers.
        Store::open_configured(&world.live.get(), world.clock.clone()).unwrap();
        Self {
            world,
            console,
            ticket: live,
            session,
            topic,
            paged,
            file,
            live_file,
            answer: Vec::new(),
        }
    }

    fn target(&self, route: Route) -> String {
        // No wildcard: a new GET variant cannot compile without a real case.
        match route {
            Route::SessionList => format!("/api/tickets/{}/sessions", self.ticket),
            Route::SessionEvents => format!("/api/sessions/{}/events?after=-1", self.session),
            Route::SessionSearch => "/api/sessions/search?q=zebra&limit=1".into(),
            Route::Ticket => format!("/api/tickets/{}", self.ticket),
            Route::Activations => "/api/roles/flywheel/activations".into(),
            Route::SkillText => "/api/skills/method/text".into(),
            Route::WorkShelf => "/api/works/cost/shelf".into(),
            Route::Role => "/api/roles/flywheel".into(),
            Route::DirectShelf => "/api/direct/flywheel/shelf".into(),
            Route::Direct => "/api/direct/flywheel".into(),
            Route::Picture => "/api/pictures/owner".into(),
            Route::Page => "/api/pages/cost".into(),
            Route::Viewer => format!("/files/{}", self.file),
            Route::File => format!("/api/files/{}", self.file),
            Route::FileText => format!("/api/files/{}/text", self.file),
            Route::FileFigures => format!("/api/files/{}/figures", self.live_file),
            Route::PostHistory => format!("/api/posts/{}/history", self.topic),
            Route::PostPage => format!("/api/posts/{}/page", self.paged),
            Route::Topic => format!("/api/topics/{}", self.topic),
            Route::Reports => "/api/reports?range=week".into(),
            Route::Search => "/api/search?q=zebra".into(),
            Route::Home
            | Route::WebSettings
            | Route::WebSettingsScript
            | Route::Association
            | Route::Enrol
            | Route::EnrolScript
            | Route::OriginScript
            | Route::ViewerScript
            | Route::LiveFileScript
            | Route::LiveProbe
            | Route::System
            | Route::Status
            | Route::Settings
            | Route::Activity
            | Route::Tickets
            | Route::Roles
            | Route::Skills
            | Route::Rounds
            | Route::Standing
            | Route::NeedsYou
            | Route::Inbox
            | Route::Recent
            | Route::Topics
            | Route::GeneralShelf
            | Route::Nav
            | Route::Pause
            | Route::PauseScript
            | Route::Origin
            | Route::Push
            | Route::OwnerAvailability
            | Route::Pages => route.name().into(),
        }
    }

    fn measure(&mut self, route: Route, query: Option<&str>) -> Taken {
        let target = query
            .map(str::to_string)
            .unwrap_or_else(|| self.target(route));
        let path = target.split('?').next().unwrap();
        assert_eq!(Route::of(path), Some(route), "{target}");
        let counted = count_operation(&mut self.world.store);
        // This is the same owner gate the socket uses, followed by the real
        // router. Synchronous handlers have returned (including worker joins)
        // before the shared counter is read; no network timing is measured.
        let session = self.world.reader.get().unwrap().as_str();
        if path.starts_with("/api/") && super::super::sessions::Route::of(path).is_none() {
            self.console.reader(None, Some(session)).unwrap();
        }
        let answer = self.console.route(&Request {
            method: "GET",
            path,
            target: &target,
            content_type: None,
            assertion: None,
            challenge: None,
            session: Some(session),
            fetch: (Some("iframe"), Some("same-origin")),
            file_name: None,
            visible: Some("1"),
            bearer: false,
            host: None,
            body: b"",
        });
        let taken = counted.taken();
        drop(counted);
        assert_eq!(
            answer.status,
            200,
            "{target}: {}",
            String::from_utf8_lossy(&answer.body)
        );
        if route == Route::SessionEvents {
            let value: Value = serde_json::from_slice(&answer.body).unwrap();
            assert_eq!(value["events"].as_array().unwrap().len(), 1);
            assert_eq!(value["events"][0]["n"], 0);
        }
        if route == Route::Search {
            let value: Value = serde_json::from_slice(&answer.body).unwrap();
            let expected = if query == Some("/api/search?q=absent") {
                0
            } else {
                20
            };
            assert_eq!(value["results"].as_array().unwrap().len(), expected);
        }
        self.answer = answer.body;
        taken
    }
}

// Query branches with materially different reads, in addition to every route.
const QUERIES: &[(Route, &str)] = &[
    (Route::Tickets, "/api/tickets?state=closed"),
    (
        Route::Tickets,
        "/api/tickets?state=closed&repo=example/widgets",
    ),
    (Route::Topics, "/api/topics?state=closed"),
    (Route::Topics, "/api/topics?state=any"),
    (Route::Topics, "/api/topics?role=flywheel"),
    (Route::Topics, "/api/topics?between=roles"),
    (Route::Search, "/api/search?q=absent"),
    (Route::Activity, "/api/activity?all=1"),
    (
        Route::Standing,
        "/api/reports/standing?repo=example/widgets",
    ),
];

pub(in crate::service::console) fn operations() -> Vec<&'static str> {
    Route::ALL
        .iter()
        .map(|r| r.name())
        .chain(QUERIES.iter().map(|(_, q)| *q))
        .collect()
}

/// The week's `filed`, over its days.
fn filed(answer: &[u8]) -> u64 {
    let value: Value = serde_json::from_slice(answer).unwrap();
    let days = value["days"].as_array().unwrap();
    days.iter().map(|day| day["filed"].as_u64().unwrap()).sum()
}

/// Reports at 1x and 10x closed tickets, all filed before the range (their
/// events stay in it), so the tickets it counts are the same (D-2615-3).
fn reports_filed_before_the_range() -> (Taken, Taken) {
    let measure = |name: &str, closed: usize| {
        let mut fixture = Fixture::new(name, History { closed, ..SMALL });
        execute(
            &fixture.world.store,
            "UPDATE tickets SET created_at = created_at - ?1 WHERE title LIKE 'quiet closed %'",
            [30 * 86_400_000_i64],
        );
        let taken = fixture.measure(Route::Reports, None);
        (taken, filed(&fixture.answer))
    };
    let (base, filed_base) = measure("reports-before-small", SMALL.closed);
    let (big, filed_big) = measure("reports-before-large", SMALL.closed * 10);
    assert_eq!(filed_base, filed_big, "filed");
    (base, big)
}

#[test]
fn reports_cost_ignores_closed_ticket_history_without_exception() {
    let (base, big) = reports_filed_before_the_range();
    compare(&[], "/api/reports", Axis::ClosedTickets, &base, &big)
        .unwrap_or_else(|why| panic!("{why}\n1x: {base:?}\n10x: {big:?}"));
}

#[test]
fn reports_cost_grows_by_a_few_steps_for_each_ticket_it_counts_as_filed() {
    let mut small = Fixture::new("reports-filed-small", SMALL);
    let history = History {
        closed: SMALL.closed * 10,
        ..SMALL
    };
    let mut large = Fixture::new("reports-filed-large", history);
    let base = small.measure(Route::Reports, None);
    let big = large.measure(Route::Reports, None);
    let added = (history.closed - SMALL.closed) as u64;
    assert_eq!(filed(&large.answer), filed(&small.answer) + added);
    assert_eq!(big.selects, base.selects, "1x: {base:?}\n10x: {big:?}");
    assert!(
        big.steps <= base.steps + 8 * added as usize,
        "1x: {base:?}\n10x: {big:?}"
    );
}

#[test]
fn ticket_2616_reads_ignore_unrelated_history() {
    let mut small = Fixture::new("t2616-small", SMALL);
    let mut closed = Fixture::new(
        "t2616-closed",
        History {
            closed: SMALL.closed * 10,
            ..SMALL
        },
    );
    let mut jobs = Fixture::new(
        "t2616-jobs",
        History {
            jobs: SMALL.jobs * 10,
            ..SMALL
        },
    );
    let mut failures = Vec::new();
    for (route, axis) in [
        (Route::System, Axis::ClosedTickets),
        (Route::Topic, Axis::ClosedTickets),
        (Route::Status, Axis::EndedJobs),
    ] {
        let a = small.measure(route, None);
        let b = if route == Route::Status {
            jobs.measure(route, None)
        } else {
            closed.measure(route, None)
        };
        if let Err(why) = compare(&[], route.name(), axis, &a, &b) {
            failures.push(format!("{why}\n1x: {a:?}\n10x: {b:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn session_events_cost_ignores_events_before_cursor() {
    let mut small = Fixture::new("session-cursor-small", SMALL);
    let mut history = SMALL;
    history.session *= 10;
    let mut large = Fixture::new("session-cursor-large", history);
    let one = small.measure(Route::SessionEvents, None);
    let ten = large.measure(Route::SessionEvents, None);
    compare(
        &[],
        Route::SessionEvents.name(),
        Axis::SessionEvents,
        &one,
        &ten,
    )
    .unwrap_or_else(|why| panic!("{why}\n1x: {one:?}\n10x: {ten:?}"));
}

#[test]
fn activity_cost_ignores_unshown_ticket_events() {
    let mut small = Fixture::new("activity-cost-small", SMALL);
    let mut history = SMALL;
    history.events *= 10;
    let mut large = Fixture::new("activity-cost-large", history);
    let baseline = small.measure(Route::Activity, None);
    let grown = large.measure(Route::Activity, None);
    assert!(
        compare(&[], "/api/activity", Axis::TicketEvents, &baseline, &grown).is_ok(),
        "activity cost grows with unshown events: 1x {baseline:?}; 10x {grown:?}"
    );
}

#[test]
fn every_get_is_bounded_on_every_history_axis() {
    let started = Instant::now();
    let mut small = Fixture::new("get-cost-small", SMALL);
    let cases: Vec<_> = Route::ALL
        .iter()
        .map(|r| (*r, r.name(), None))
        .chain(QUERIES.iter().map(|(r, q)| (*r, *q, Some(*q))))
        .collect();
    for entry in EXCEPTIONS
        .iter()
        .filter(|e| e.operation != crate::testing::history_cost::TICK)
    {
        assert!(
            operations().contains(&entry.operation),
            "unmeasured exception: {entry}"
        );
    }
    let base: Vec<_> = cases
        .iter()
        .map(|(r, _, q)| small.measure(*r, *q))
        .collect();
    let mut failures = Vec::new();
    for axis in AXES {
        let mut history = SMALL;
        match axis {
            Axis::ClosedTickets => history.closed *= 10,
            Axis::TicketEvents => history.events *= 10,
            Axis::SessionEvents => history.session *= 10,
            Axis::EndedJobs => history.jobs *= 10,
        }
        let mut large = Fixture::new(&format!("get-cost-{axis:?}"), history);
        for ((route, name, query), small) in cases.iter().zip(&base) {
            let reports = (*route == Route::Reports && matches!(axis, Axis::ClosedTickets))
                .then(reports_filed_before_the_range);
            let own;
            let (small, big) = match &reports {
                Some((small, big)) => (small, big),
                None => {
                    own = large.measure(*route, *query);
                    (small, &own)
                }
            };
            if let Err(why) = compare(EXCEPTIONS, name, axis, small, big) {
                failures.push(format!("{why}\n1x: {small:?}\n10x: {big:?}"));
            }
        }
    }
    eprintln!("complete GET cost matrix: {:?}", started.elapsed());
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
