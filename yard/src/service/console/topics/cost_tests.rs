//! Console read costs (t-1189, t-1322): badges, topic lists, Direct and
//! mark-all-read work from live roots or a keyed page, not every thread
//! ever, so their work stays bounded as closed topics pile up.

use serde_json::Value;

use super::inbox::inbox;
use super::{nav, needs_you};
use crate::store::testing::count_work;
use crate::store::{Ended, Exit, NewPost, OWNER, PostKind, Store, Subject, YARDD};

#[test]
fn standup_lookup_ignores_closed_standup_history() {
    let measure = |count: i64| {
        let (mut store, _) = crate::store::testing::store();
        crate::store::testing::execute(
            &store,
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < ?1) INSERT INTO standups (started_at, closed_at) SELECT x, x FROM n",
            [count],
        );
        let work = count_work(&mut store);
        assert!(store.standup_state(42).unwrap().is_none());
        work.taken()
    };
    let (small, big) = (measure(1000), measure(10000));
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} vs {big:?}");
}

pub(super) const ROLES: [&str; 2] = ["flywheel", "switchyard"];

pub(super) fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>) -> i64 {
    said(store, PostKind::Post, sender, to, reply_to)
}

fn said(store: &Store, kind: PostKind, sender: &str, to: &str, reply_to: Option<i64>) -> i64 {
    let new = NewPost {
        sender: sender.to_string(),
        addressee: reply_to.is_none().then(|| to.to_string()),
        kind,
        ticket: None,
        reply_to,
        body: format!("From {sender}.\nMore."),
    };
    store.new_post(&new).unwrap().id
}

/// A store holding `closed` settled threads, each answered and resolved
/// before anything else, then what the badges show: a question a role asked
/// the owner, an open thread with an unread reply, and a closed one with a
/// reply after its settling.
pub(super) fn store(closed: usize) -> Store {
    let (store, _) = crate::store::testing::store();
    for n in 0..closed {
        let role = ROLES[n % 2];
        let root = post(&store, OWNER, role, None);
        post(&store, role, "", Some(root));
        store.resolve_topic(root, YARDD, None).unwrap();
        let later = post(&store, role, "", Some(root));
        store.mark_read(root, later).unwrap();
    }
    said(&store, PostKind::Question, "flywheel", OWNER, None);
    let asked = post(&store, OWNER, "switchyard", None);
    post(&store, "switchyard", "", Some(asked));
    for _ in 0..100 {
        post(&store, OWNER, "", Some(asked));
    }
    let settled = post(&store, OWNER, "flywheel", None);
    store.resolve_topic(settled, YARDD, None).unwrap();
    post(&store, "flywheel", "", Some(settled));
    store
}

/// Each read's work `(selects, steps in thousands)` on `store`, with its reply.
fn reads(store: &mut Store) -> Vec<(&'static str, (usize, usize), Value)> {
    type Read = fn(&Store) -> Value;
    let list: [(&'static str, Read); 3] = [
        ("nav", |store| nav(store, &ROLES, &ROLES, false).unwrap()),
        ("needs-you", |store| needs_you(store).unwrap()),
        ("inbox", |store| inbox(store, &ROLES).unwrap()),
    ];
    list.into_iter()
        .map(|(name, read)| {
            let work = count_work(store);
            let reply = read(store);
            (name, work.taken(), reply)
        })
        .collect()
}

/// Manual CPU diagnostic: production-sized history, long bodies and running
/// jobs. Timing is not a CI gate; small cost and equivalence tests guard
/// against a saturated service and missing or misleading page content.
#[test]
#[ignore = "manual production-sized CPU diagnostic"]
fn many_open_threads_read_cost() {
    let (mut store, _) = crate::store::testing::store();
    let mut routing = crate::store::testing::routing();
    for role in ROLES {
        routing.activating.insert(
            role.into(),
            crate::store::Activating {
                wake_on: Vec::new(),
                max_parallel: 20,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
    }
    let mut running = Vec::new();
    for n in 0..4945 {
        let role = ROLES[n % 2];
        let root = store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: Some(role.into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Long board message. ".repeat(200),
            })
            .unwrap()
            .id;
        let replies = if n >= 3791 { 2 } else { 3 };
        for _ in 0..replies {
            store
                .new_post(&NewPost {
                    sender: role.into(),
                    addressee: None,
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: Some(root),
                    body: "Long reply. ".repeat(300),
                })
                .unwrap();
        }
        if n < 20 {
            running.push((role, root));
        }
        if n >= 1500 {
            store.resolve_topic(root, YARDD, None).unwrap();
            store.mark_read(root, root + replies).unwrap();
        } else {
            store.pick_up(role, &[root]).unwrap();
            store.react(root, role, "👍").unwrap();
        }
    }
    store = store.with_routing(routing);
    for (role, root) in running {
        let job = store
            .start_activation(
                role,
                Subject::parse(&format!("topic:{root}")).unwrap(),
                OWNER,
            )
            .unwrap();
        store
            .mark_running(
                job.id,
                &crate::store::Started {
                    key: format!("running-{root}"),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let start = crate::cpu_time::thread().unwrap();
    let topics = store.live_topics().unwrap();
    let loaded = crate::cpu_time::thread().unwrap();
    let threads = topics
        .into_iter()
        .map(|topic| super::Thread::read(&store, topic).unwrap())
        .collect::<Vec<_>>();
    let facts = crate::cpu_time::thread().unwrap();
    eprintln!(
        "live topics {:?}; Thread::read {:?}; {} live threads",
        loaded - start,
        facts - loaded,
        threads.len()
    );
    let start = crate::cpu_time::thread().unwrap();
    let direct_threads = super::live_direct_threads(&store, "flywheel").unwrap();
    eprintln!(
        "Direct live load and facts {:?}; {} threads",
        crate::cpu_time::thread().unwrap() - start,
        direct_threads.len()
    );
    let jobs = store.active_activations().unwrap();
    let start = crate::cpu_time::thread().unwrap();
    super::needs_you_with(&store, &threads, &jobs).unwrap();
    let needs = crate::cpu_time::thread().unwrap();
    for thread in &threads {
        super::summary_with(&store, &thread.topic, Some(&jobs)).unwrap();
    }
    let summary = crate::cpu_time::thread().unwrap();
    for thread in &threads {
        super::show::thread_summary_with(&store, &ROLES, thread, Some(&jobs)).unwrap();
    }
    let rows = crate::cpu_time::thread().unwrap();
    eprintln!(
        "needs {:?}; summary {:?}; full rows {:?}",
        needs - start,
        summary - needs,
        rows - summary
    );
    for (name, read) in [
        ("inbox", inbox as fn(&Store, &[&str]) -> _),
        ("direct", |store: &Store, roles: &[&str]| {
            Ok(super::direct(store, roles, "flywheel", None)?.unwrap())
        }),
    ] {
        for sample in 1..=3 {
            let work = count_work(&mut store);
            let start = crate::cpu_time::thread();
            let reply = read(&store, &ROLES).unwrap();
            let elapsed = start.zip(crate::cpu_time::thread()).map(|(a, b)| b - a);
            let cost = work.taken();
            eprintln!("{name} sample {sample}: {elapsed:?}, SQL {cost:?}");
            if name == "inbox" {
                assert_eq!(reply["unread"].as_array().unwrap().len(), 1500);
            } else {
                assert_eq!(reply["topics"].as_array().unwrap().len(), 30);
                assert_eq!(reply["unread"]["count"], 750);
            }
        }
    }
}

#[test]
fn between_cost_ignores_closed_history() {
    fn work(closed: usize) -> Vec<(usize, usize)> {
        let mut store = store(closed);
        store
            .open_work(&crate::store::NewWork {
                slug: "empty".into(),
                name: "Empty".into(),
                scope: "Threads".into(),
                keeper: None,
                by: OWNER.into(),
            })
            .unwrap();
        for _ in 0..closed {
            let root = post(&store, "flywheel", "switchyard", None);
            store.resolve_topic(root, YARDD, None).unwrap();
            let notice = said(&store, PostKind::Alert, YARDD, "flywheel", None);
            store.resolve_topic(notice, YARDD, None).unwrap();
        }
        for _ in 0..110 {
            post(&store, "flywheel", "switchyard", None);
        }
        let first = super::list(
            &store,
            &ROLES,
            &super::Query::parse("between=roles").unwrap(),
        )
        .unwrap();
        let before = first["next_before"].as_i64().unwrap();
        let counted = count_work(&mut store);
        let mut costs = Vec::new();
        let mut previous = (0, 0);
        for query in [
            "between=roles".to_string(),
            "between=roles&work=empty".to_string(),
            "between=roles&role=flywheel".to_string(),
            "between=roles&role=absent".to_string(),
            "between=roles&ticket=t-999999".to_string(),
            "between=roles&general=1".to_string(),
            "between=roles&needs=1".to_string(),
            format!("between=roles&before={before}"),
        ] {
            super::list(&store, &ROLES, &super::Query::parse(&query).unwrap()).unwrap();
            let now = counted.taken();
            costs.push((now.0 - previous.0, now.1 - previous.1));
            previous = now;
        }
        let config = crate::config::Config::parse(
            &crate::config::testing::full("yard.db"),
            std::path::Path::new("."),
        )
        .unwrap();
        let cli = crate::cli::Cli::try_parse_from(["yard", "topic", "list", "--between", "roles"])
            .unwrap();
        crate::cli::execute_store(&cli.command, &store, &config, &mut std::io::empty()).unwrap();
        let now = counted.taken();
        costs.push((now.0 - previous.0, now.1 - previous.1));
        costs
    }
    for (small, big) in work(40).into_iter().zip(work(400)) {
        assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
        assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
    }
}

#[test]
fn list_cost_ignores_closed_history() {
    fn work(closed: usize) -> Vec<(&'static str, (usize, usize))> {
        let mut store = store(closed);
        let counted = count_work(&mut store);
        let mut previous = (0, 0);
        let mut costs = Vec::new();
        for query in [
            "state=open",
            "state=closed",
            "state=any",
            "state=closed&needs=1",
            "state=any&needs=1",
        ] {
            super::list(&store, &ROLES, &super::Query::parse(query).unwrap()).unwrap();
            let now = counted.taken();
            costs.push((query, (now.0 - previous.0, now.1 - previous.1)));
            previous = now;
        }
        costs
    }
    for ((query, small), (_, big)) in work(40).into_iter().zip(work(400)) {
        assert!(
            big.0 * 5 <= small.0 * 6,
            "{query}: {small:?} versus {big:?}"
        );
        assert!(
            big.1 * 5 <= small.1.max(1) * 6,
            "{query}: {small:?} versus {big:?}"
        );
    }
}

#[test]
fn filtered_pages_ignore_closed_history() {
    fn work(closed: usize) -> Vec<(String, (usize, usize))> {
        let mut store = store(closed);
        store
            .open_work(&crate::store::NewWork {
                slug: "history".into(),
                name: "History".into(),
                scope: "Threads".into(),
                keeper: None,
                by: OWNER.into(),
            })
            .unwrap();
        let mut routing = crate::store::testing::routing();
        routing.roles = vec!["flywheel".into(), "switchyard".into(), "rare".into()];
        store = store.with_routing(routing);
        let root = post(&store, OWNER, "flywheel", None);
        store.subscribe_topic(root, "rare").unwrap();
        store.place_topic(root, Some("history"), OWNER).unwrap();
        store.resolve_topic(root, YARDD, None).unwrap();
        for _ in 0..closed {
            let notice = said(&store, PostKind::Alert, YARDD, OWNER, None);
            store.resolve_topic(notice, YARDD, None).unwrap();
        }
        let counted = count_work(&mut store);
        let mut previous = (0, 0);
        let mut costs = Vec::new();
        for state in ["closed", "any"] {
            for filter in [
                "role=absent",
                "role=",
                "role=rare",
                "ticket=t-999999",
                "general=1",
                "general=1&order=started",
                "general=1&all=1",
                "role=rare&work=history",
                "role=rare&general=1",
            ] {
                let query = format!("state={state}&{filter}");
                super::list(&store, &ROLES, &super::Query::parse(&query).unwrap()).unwrap();
                let now = counted.taken();
                costs.push((query, (now.0 - previous.0, now.1 - previous.1)));
                previous = now;
            }
        }
        costs
    }
    for ((query, small), (_, big)) in work(40).into_iter().zip(work(400)) {
        assert!(
            big.0 * 5 <= small.0 * 6,
            "{query}: {small:?} versus {big:?}"
        );
        assert!(
            big.1 * 5 <= small.1.max(1) * 6,
            "{query}: {small:?} versus {big:?}"
        );
    }
}

#[test]
fn direct_cost_ignores_closed_history() {
    fn work(closed: usize) -> (usize, usize) {
        let mut store = store(closed);
        let counted = count_work(&mut store);
        super::direct(&store, &ROLES, "flywheel", None).unwrap();
        counted.taken()
    }
    let (small, big) = (work(40), work(400));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn mark_all_cost_ignores_closed_history() {
    fn work(closed: usize) -> (usize, usize) {
        let mut store = store(closed);
        let counted = count_work(&mut store);
        let marked = super::channel::mark(
            &store,
            &ROLES,
            super::channel::Channel::Role("flywheel".into()),
        )
        .unwrap();
        let cost = counted.taken();
        assert_eq!(marked, Some(2));
        assert_eq!(
            super::channel::mark(
                &store,
                &ROLES,
                super::channel::Channel::Role("flywheel".into())
            )
            .unwrap(),
            Some(0)
        );
        cost
    }
    let (small, big) = (work(40), work(400));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn channel_lists_and_marks_ignore_closed_history() {
    fn work(closed: usize) -> Vec<(usize, usize)> {
        let mut store = store(closed);
        store
            .open_work(&crate::store::NewWork {
                slug: "history".into(),
                name: "History".into(),
                scope: "Threads".into(),
                keeper: None,
                by: OWNER.into(),
            })
            .unwrap();
        for topic in store.all_topics().unwrap() {
            store
                .place_topic(topic.root.id, Some("history"), OWNER)
                .unwrap();
        }
        let counted = count_work(&mut store);
        let mut costs = Vec::new();
        let mut previous = (0, 0);
        for state in ["open", "closed", "any"] {
            super::list(
                &store,
                &ROLES,
                &super::Query::parse(&format!("work=history&state={state}")).unwrap(),
            )
            .unwrap();
            let now = counted.taken();
            costs.push((now.0 - previous.0, now.1 - previous.1));
            previous = now;
        }
        super::channel::mark(
            &store,
            &ROLES,
            super::channel::Channel::Work("history".into()),
        )
        .unwrap();
        let now = counted.taken();
        costs.push((now.0 - previous.0, now.1 - previous.1));
        costs
    }
    for (name, (small, big)) in ["open", "closed", "any", "mark"]
        .into_iter()
        .zip(work(40).into_iter().zip(work(400)))
    {
        assert!(big.0 * 5 <= small.0 * 6, "{name}: {small:?} versus {big:?}");
        assert!(
            big.1 * 5 <= small.1.max(1) * 6,
            "{name}: {small:?} versus {big:?}"
        );
    }
}

#[test]
fn dismissed_yardd_notice_leaves_general_until_a_person_replies() {
    let (store, clock) = crate::store::testing::store();
    let root = said(&store, PostKind::Alert, YARDD, OWNER, None);
    assert!(store.general_last(&ROLES).unwrap().is_some());
    store.dismiss_waiting(&[root]).unwrap();
    assert!(store.general_last(&ROLES).unwrap().is_none());
    clock.advance(std::time::Duration::from_secs(1));
    let reply = post(&store, OWNER, "all", Some(root));
    assert_eq!(
        store.general_last(&ROLES).unwrap(),
        Some(store.post(reply).unwrap().at.0)
    );
}

#[test]
fn nav_cost_ignores_resolved_yardd_notice_history() {
    fn work(closed: usize) -> (usize, usize) {
        let (mut store, _) = crate::store::testing::store();
        said(&store, PostKind::Post, OWNER, "all", None);
        for _ in 0..closed {
            let root = said(&store, PostKind::Alert, YARDD, OWNER, None);
            store.resolve_topic(root, YARDD, None).unwrap();
        }
        let counted = count_work(&mut store);
        let answer = nav(&store, &ROLES, &ROLES, false).unwrap();
        assert!(answer["general"]["last_at"].is_number());
        counted.taken()
    }
    let (small, big) = (work(40), work(400));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn nav_state_cost_ignores_ended_activations() {
    fn work(ended: usize) -> (usize, usize) {
        let (store, _) = crate::store::testing::store();
        let (mut store, job) = crate::store::testing::as_running_activation(store, "flywheel");
        store
            .end_activation(job, Exit::Stopped, &Ended::default())
            .unwrap();
        for _ in 0..ended {
            let job = store
                .start_activation("flywheel", Subject::parse("improve").unwrap(), OWNER)
                .unwrap()
                .id;
            store
                .end_activation(job, Exit::Stopped, &Ended::default())
                .unwrap();
        }
        let counted = count_work(&mut store);
        let answer = nav(&store, &ROLES, &ROLES, false).unwrap();
        assert_eq!(answer["direct"][0]["state"], "idle");
        counted.taken()
    }
    let (small, big) = (work(40), work(4000));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn nav_state_cost_ignores_queued_activations() {
    fn work(queued: usize) -> (usize, usize) {
        let (mut store, _) = crate::store::testing::store();
        let now = store.now().0;
        crate::store::testing::queued_activations(&store, "flywheel", queued, now);
        let counted = count_work(&mut store);
        let answer = nav(&store, &ROLES, &ROLES, false).unwrap();
        assert_eq!(answer["direct"][0]["state"], "idle");
        counted.taken()
    }
    let (small, big) = (work(40), work(4000));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn ticket_list_cost_ignores_closed_ticket_history() {
    use crate::service::console::tickets::{Filter, list};
    use crate::store::testing::ticket;
    fn work(closed: usize) -> (usize, usize) {
        let (mut store, _) = crate::store::testing::store();
        for n in 0..closed {
            let id = ticket(&store, &format!("old {n}"), &[]).id;
            store.set_milestone(id, Some("release")).unwrap();
            store.close_ticket(id).unwrap();
        }
        let open = ticket(&store, "open", &[]).id;
        store.set_milestone(open, Some("release")).unwrap();
        let counted = count_work(&mut store);
        let result = list(&store, Filter::Open).unwrap().unwrap();
        assert_eq!(result["tickets"].as_array().unwrap().len(), 1);
        counted.taken()
    }
    let (small, big) = (work(40), work(400));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn badge_reads_cost_the_same_with_ten_times_the_closed_threads() {
    let (mut small, mut big) = (store(40), store(400));
    let (small, big) = (reads(&mut small), reads(&mut big));
    for ((name, (selects, steps), reply), (_, (big_selects, big_steps), big_reply)) in
        small.iter().zip(&big)
    {
        assert!(
            *big_selects * 5 <= *selects * 6,
            "{name}: {selects} statements with 40 closed threads, {big_selects} with 400"
        );
        // 20%, with the thousand-step rounding of the count.
        assert!(
            *big_steps * 5 <= (*steps).max(1) * 6,
            "{name}: {steps}k SQL steps with 40 closed threads, {big_steps}k with 400"
        );
        let shown = |reply: &Value| {
            ["needs", "unread", "topics"].map(|list| reply[list].as_array().map(Vec::len))
        };
        assert_eq!(shown(reply), shown(big_reply), "{name}");
    }
    // The question is owed in both stores; the threads with unread replies
    // are listed in both.
    let (nav, big_nav) = (&small[0].2, &big[0].2);
    assert_eq!(nav["needs_you"], 1, "{nav}");
    assert_eq!(big_nav["needs_you"], 1, "{big_nav}");
    let inbox = &small[2].2;
    assert!(!inbox["needs"].as_array().unwrap().is_empty(), "{inbox}");
    assert!(!inbox["unread"].as_array().unwrap().is_empty(), "{inbox}");
}
