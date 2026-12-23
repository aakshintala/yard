use std::time::Duration;

use super::*;
use crate::store::ParkRouting;
use crate::store::testing::store;

fn note(sender: &str, to: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "hello".to_string(),
    }
}

fn reply(sender: &str, reply_to: i64) -> NewPost {
    NewPost {
        addressee: None,
        kind: PostKind::Post,
        reply_to: Some(reply_to),
        body: "noted".to_string(),
        ..note(sender, "all")
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// surveyor and switchyard start activations; flywheel does too, with
/// no daily budget.
fn routing() -> ParkRouting {
    ParkRouting {
        roles: names(&["surveyor", "flywheel", "switchyard", "design"]),
        starting: names(&["surveyor", "flywheel", "switchyard"]),
        unbudgeted: names(&["flywheel"]),
        budgeted: names(&["surveyor", "switchyard"]),
        ..Default::default()
    }
}

fn subscribed(store: &Store, root: i64) -> Vec<String> {
    let mut names = store.subscribers(root).unwrap();
    names.sort();
    names
}

/// The activations `post` starts, in name order.
fn starts(store: &Store, post: &crate::store::posts::Post) -> Vec<PostActivation> {
    let mut all = store.post_activations(post).unwrap();
    all.sort_by_key(|start| match start {
        PostActivation::Starts(name) | PostActivation::Unbudgeted(name) => name.clone(),
    });
    all
}

/// The ids of the posts `name` gets through `yard wait`.
fn gets(store: &Store, name: &str) -> Vec<i64> {
    store
        .read_posts(&PostFilter {
            addressee: name,
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        .map(|post| post.id)
        .collect()
}

#[test]
fn starting_being_the_addressee_posting_and_a_tag_subscribe() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    // Starting and being the root's addressee.
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    assert_eq!(subscribed(&store, root), names(&["surveyor", "switchyard"]));
    // A role that is not subscribed posts in the thread: it is subscribed.
    store.new_post(&reply("design", root)).unwrap();
    // The owner posts in it too.
    store.new_post(&reply(OWNER, root)).unwrap();
    // A tag subscribes the name tagged.
    store
        .new_post_tagged(&reply(OWNER, root), &names(&["flywheel"]))
        .unwrap();
    assert_eq!(
        subscribed(&store, root),
        names(&["design", "flywheel", OWNER, "surveyor", "switchyard"])
    );
    // A root to `all` subscribes only its writer.
    let all = store.new_post(&note("surveyor", "all")).unwrap().id;
    assert_eq!(subscribed(&store, all), names(&["surveyor"]));
}

#[test]
fn subscribe_and_unsubscribe_change_who_gets_the_thread() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let first = store.new_post(&reply("switchyard", root)).unwrap().id;
    // Through any post of the thread; again changes nothing.
    assert_eq!(store.subscribe_topic(first, "design").unwrap(), root);
    store.subscribe_topic(root, "design").unwrap();
    assert_eq!(
        subscribed(&store, root),
        names(&["design", "surveyor", "switchyard"])
    );
    let later = store.new_post(&reply("surveyor", root)).unwrap().id;
    // `yard wait` reads on from its cursor, here the post before `later`.
    let after_first = |ids: Vec<i64>| ids.into_iter().filter(|id| *id > first).collect::<Vec<_>>();
    assert_eq!(after_first(gets(&store, "design")), [later]);
    // Unsubscribed, it gets nothing more; unsubscribing again changes nothing.
    assert_eq!(store.unsubscribe_topic(root, "design").unwrap(), root);
    store.unsubscribe_topic(root, "design").unwrap();
    store.new_post(&reply("surveyor", root)).unwrap();
    assert!(gets(&store, "design").iter().all(|id| *id <= later));
    // The owner may; a name that is no configured role may not.
    store.subscribe_topic(root, OWNER).unwrap();
    assert!(store.is_subscribed(root, OWNER).unwrap());
    let refused = store.subscribe_topic(root, "stranger");
    assert!(
        matches!(&refused, Err(StoreError::Board(text)) if text.contains("stranger")),
        "{refused:?}"
    );
    assert!(store.unsubscribe_topic(root, "stranger").is_err());
}

#[test]
fn every_post_reaches_every_subscriber_but_its_writer_and_no_one_else() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let reply_id = store.new_post(&reply("switchyard", root)).unwrap().id;
    assert_eq!(gets(&store, "switchyard"), [root]);
    assert_eq!(gets(&store, "surveyor"), [reply_id]);
    // An unsubscribed name gets nothing.
    assert!(gets(&store, "flywheel").is_empty());
    assert!(gets(&store, OWNER).is_empty());
    // A root to `all` reaches every name once; its replies reach only
    // those subscribed.
    let all = store.new_post(&note("design", "all")).unwrap().id;
    for name in ["flywheel", OWNER] {
        assert_eq!(gets(&store, name), [all], "{name}");
    }
    assert_eq!(gets(&store, "surveyor"), [reply_id, all]);
    assert!(!gets(&store, "design").contains(&all));
    let in_all = store.new_post(&reply("flywheel", all)).unwrap().id;
    assert_eq!(gets(&store, "design").last(), Some(&in_all));
    assert_eq!(gets(&store, OWNER), [all]);
}

#[test]
fn a_post_starts_each_subscribed_role_but_its_writer_under_its_budget() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    store.subscribe_topic(root, "flywheel").unwrap();
    // A reply that concerns neither starts neither (t-1465).
    let line = store.new_post(&reply("surveyor", root)).unwrap();
    assert!(starts(&store, &line).is_empty());
    // surveyor answers flywheel's post naming them, and names switchyard:
    // switchyard starts, and flywheel, with no budget, is counted instead.
    let asked = store
        .new_post_tagged(&reply("flywheel", root), &names(&["surveyor"]))
        .unwrap();
    let line = store
        .new_post_tagged(&reply("surveyor", asked.id), &names(&["switchyard"]))
        .unwrap();
    assert_eq!(
        starts(&store, &line),
        [
            PostActivation::Unbudgeted("flywheel".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
    // The owner's reply starts every subscribed role, flywheel too.
    let owners = store.new_post(&reply(OWNER, root)).unwrap();
    assert_eq!(
        starts(&store, &owners),
        [
            PostActivation::Starts("flywheel".into()),
            PostActivation::Starts("surveyor".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
    // An unsubscribed role is not started.
    store.unsubscribe_topic(root, "switchyard").unwrap();
    let line = store.new_post(&reply("surveyor", asked.id)).unwrap();
    assert_eq!(
        starts(&store, &line),
        [PostActivation::Unbudgeted("flywheel".into()),]
    );
}

#[test]
fn a_reply_given_to_is_refused_and_goes_to_all_without_it() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    for to in ["switchyard", "all"] {
        let given = NewPost {
            addressee: Some(to.into()),
            ..reply("surveyor", root)
        };
        let refused = store.new_post(&given);
        assert!(
            matches!(&refused, Err(StoreError::Board(text)) if text.contains("drop --to")),
            "{refused:?}"
        );
    }
    let line = store.new_post(&reply("surveyor", root)).unwrap();
    assert_eq!(line.addressee, "all");
}

#[test]
fn the_migration_subscribes_each_member_but_a_muted_one_and_drops_topic_members() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let other = store.new_post(&note("surveyor", "design")).unwrap().id;
    // The tables as they were before.
    store
        .conn
        .execute_batch(
            "DROP TABLE subscriptions; DROP TABLE topic_roots;
             CREATE TABLE topic_members (
                 topic    INTEGER NOT NULL REFERENCES posts (id),
                 name     TEXT    NOT NULL,
                 since    INTEGER NOT NULL,
                 added_by TEXT    NOT NULL,
                 muted    INTEGER NOT NULL DEFAULT 0 CHECK (muted IN (0, 1)),
                 PRIMARY KEY (topic, name)
             ) STRICT;",
        )
        .unwrap();
    for (topic, name, muted) in [
        (root, "surveyor", 0),
        (root, "switchyard", 0),
        (root, OWNER, 1),
        (other, "surveyor", 1),
        (other, "design", 0),
    ] {
        store
            .conn
            .execute(
                "INSERT INTO topic_members (topic, name, since, added_by, muted)
                 VALUES (?1, ?2, 5, 'surveyor', ?3)",
                rusqlite::params![topic, name, muted],
            )
            .unwrap();
    }
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612160641_subscriptions")
        .unwrap();
    store.conn.execute_batch(sql).unwrap();
    assert_eq!(subscribed(&store, root), names(&["surveyor", "switchyard"]));
    assert_eq!(subscribed(&store, other), names(&["design"]));
    // Both stay roots, though a thread may lose every subscriber.
    assert!(store.is_root(&store.post(other).unwrap()).unwrap());
    let gone: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'topic_members'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(gone, 0);
}

#[test]
fn a_post_in_a_thread_with_a_subscriber_with_no_budget_is_stored_and_starts_nothing() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    assert!(!store.is_subscribed(root, "flywheel").unwrap());
    // Only the owner tags a role with no daily budget, and starts it.
    let tagged = store
        .new_post_tagged(&reply(OWNER, root), &names(&["flywheel"]))
        .unwrap();
    assert!(
        starts(&store, &tagged).contains(&PostActivation::Starts("flywheel".into())),
        "{:?}",
        starts(&store, &tagged)
    );
    assert!(store.is_subscribed(root, "flywheel").unwrap());
    // A role's post that concerns flywheel is stored and starts whom it
    // names but flywheel, which it counts as unstarted.
    let told = store
        .new_post_tagged(
            &reply("flywheel", root),
            &names(&["surveyor", "switchyard"]),
        )
        .unwrap();
    let asked = store
        .new_post_tagged(&reply("surveyor", told.id), &names(&["switchyard"]))
        .unwrap();
    assert_eq!(
        starts(&store, &asked),
        [
            PostActivation::Unbudgeted("flywheel".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
    let again = store
        .new_post_tagged(&reply("switchyard", told.id), &names(&["surveyor"]))
        .unwrap();
    assert_eq!(
        starts(&store, &again),
        [
            PostActivation::Unbudgeted("flywheel".into()),
            PostActivation::Starts("surveyor".into())
        ]
    );
    assert_eq!(store.unstarted().unwrap()[0].count, 2);
}

#[test]
fn trouble_keeps_the_decision_made_when_the_post_was_written() {
    let (store, _) = store();
    // Written while flywheel had a budget: it started, so it never counts.
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(budgeted);
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
    // Written without one: it counts; a budget forgets it, and taking
    // the budget away again does not bring it back.
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(budgeted);
    assert!(store.unstarted().unwrap().is_empty());
    assert!(
        store
            .with_routing(routing())
            .unstarted()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_roles_post_to_a_role_with_no_budget_starts_none_and_the_owners_starts_it() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let roles = store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(
        store.post_activations(&roles).unwrap(),
        [PostActivation::Unbudgeted("flywheel".into())]
    );
    let owners = NewPost {
        body: "the same".into(),
        ..note("owner", "flywheel")
    };
    let owners = store.new_post(&owners).unwrap();
    assert_eq!(
        starts(&store, &owners),
        [PostActivation::Starts("flywheel".into())]
    );
    // A role with a budget starts; a long session (no table) is never
    // started by yardd; a post to oneself starts nothing.
    let budgeted = store.new_post(&note("surveyor", "switchyard")).unwrap();
    assert_eq!(
        store.post_activations(&budgeted).unwrap(),
        [PostActivation::Starts("switchyard".into())]
    );
    let long = store.new_post(&note("surveyor", "design")).unwrap();
    assert!(store.post_activations(&long).unwrap().is_empty());
    // The owner's tag starts each tagged role once, and subscribes it.
    let tagged = store
        .new_post_tagged(
            &reply("owner", owners.id),
            &names(&["flywheel", "switchyard"]),
        )
        .unwrap();
    assert_eq!(
        store.post_activations(&tagged).unwrap(),
        [
            PostActivation::Starts("flywheel".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
}

#[test]
fn unstarted_counts_posts_to_a_role_with_no_budget_until_it_writes_in_their_topic() {
    let (store, clock) = store();
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
    let first = store.new_post(&note("surveyor", "flywheel")).unwrap();
    clock.advance(Duration::from_millis(5));
    let second = store.new_post(&note("switchyard", "flywheel")).unwrap();
    // The owner's post started flywheel, so it does not count.
    store.new_post(&note("owner", "flywheel")).unwrap();
    let unstarted = store.unstarted().unwrap();
    assert_eq!(
        unstarted,
        [Unstarted {
            role: "flywheel".into(),
            count: 2,
            since: first.at,
        }]
    );
    // flywheel writes in the first topic: that post stops counting.
    store.new_post(&reply("flywheel", first.id)).unwrap();
    let unstarted = store.unstarted().unwrap();
    assert_eq!((unstarted[0].count, unstarted[0].since), (1, second.at));
    store.new_post(&reply("flywheel", second.id)).unwrap();
    assert!(store.unstarted().unwrap().is_empty());
    // A budget clears it whatever is stored.
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    assert!(store.with_routing(budgeted).unstarted().unwrap().is_empty());
}

#[test]
fn a_role_with_activations_off_keeps_its_unstarted_posts_until_it_gets_a_budget() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    // flywheel's activations go off: no budget was given, so nothing is
    // forgotten, and it is left out while it does not activate.
    let off = ParkRouting {
        starting: names(&["surveyor", "switchyard"]),
        unbudgeted: Vec::new(),
        ..routing()
    };
    let store = store.with_routing(off);
    assert!(store.unstarted().unwrap().is_empty());
    // Back on with no budget: the post still counts.
    let store = store.with_routing(routing());
    assert_eq!(store.unstarted().unwrap()[0].count, 1);
}

#[test]
fn a_budget_given_while_activations_are_off_forgets_the_history_for_good() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    assert_eq!(store.unstarted().unwrap().len(), 1);
    // flywheel's activations go off and it gets a budget in the same
    // config: the history is forgotten though it does not activate.
    let off_with_budget = ParkRouting {
        starting: names(&["surveyor", "switchyard"]),
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    let store = store.with_routing(off_with_budget);
    assert!(store.unstarted().unwrap().is_empty());
    // The budget goes and activations come back: nothing returns.
    let store = store.with_routing(routing());
    assert!(store.unstarted().unwrap().is_empty());
}

#[test]
fn a_failed_forgetting_is_an_error_not_a_budget_that_forgot() {
    let dir = crate::testing::TempDir::new("forget", "routing");
    let path = dir.join("yard.db");
    let _ = std::fs::remove_file(&path);
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&path, clock.clone())
        .unwrap()
        .with_routing(routing());
    store.new_post(&note("surveyor", "flywheel")).unwrap();
    // Another connection holds the write lock.
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    store.conn.busy_timeout(Duration::ZERO).unwrap();
    let budgeted = ParkRouting {
        unbudgeted: Vec::new(),
        budgeted: names(&["surveyor", "flywheel", "switchyard"]),
        ..routing()
    };
    assert!(store.try_with_routing(budgeted).is_err());
    other.execute_batch("ROLLBACK").unwrap();
    // The entry is still there for the store that did not forget it.
    let store = Store::open(&path, clock).unwrap().with_routing(routing());
    assert_eq!(store.unstarted().unwrap().len(), 1);
}

#[test]
fn a_root_to_all_starts_every_activating_role_but_its_writer_and_its_replies_start_only_subscribers()
 {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "all")).unwrap();
    assert_eq!(subscribed(&store, root.id), names(&["surveyor"]));
    assert_eq!(
        starts(&store, &root),
        [
            PostActivation::Unbudgeted("flywheel".into()),
            PostActivation::Starts("switchyard".into())
        ]
    );
    let owners = store.new_post(&note(OWNER, "all")).unwrap();
    assert_eq!(starts(&store, &owners).len(), 3);
    // A role's reply naming nobody starts none; one naming the root's
    // writer starts them.
    let line = store.new_post(&reply("switchyard", root.id)).unwrap();
    assert!(starts(&store, &line).is_empty());
    let line = store
        .new_post_tagged(&reply("switchyard", root.id), &names(&["surveyor"]))
        .unwrap();
    assert_eq!(
        starts(&store, &line),
        [PostActivation::Starts("surveyor".into())]
    );
}

#[test]
fn a_name_subscribed_later_does_not_get_the_replies_written_before() {
    let (store, clock) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let early = store.new_post(&reply("switchyard", root)).unwrap().id;
    clock.advance(Duration::from_secs(10));
    store.subscribe_topic(root, "design").unwrap();
    clock.advance(Duration::from_secs(10));
    let late = store.new_post(&reply("surveyor", root)).unwrap().id;
    // The root was written before it subscribed: not its post either (D-891-2).
    assert_eq!(gets(&store, "design"), [late]);
    assert!(!gets(&store, "design").contains(&early));
}

/// `routing()` with the activation entries `yardd` queues from: flywheel
/// has no daily budget.
fn activating_routing() -> ParkRouting {
    let entry = |budget| crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 3,
        max_minutes: 30,
        max_tokens_per_day: budget,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    let mut routing = routing();
    for (name, budget) in [
        ("surveyor", Some(1000)),
        ("switchyard", Some(1000)),
        ("flywheel", None),
    ] {
        routing.activating.insert(name.into(), entry(budget));
    }
    routing
}

/// The roles with an activation queued, in name order.
fn queued(store: &Store) -> Vec<String> {
    let mut roles: Vec<String> = store
        .activations(None, None)
        .unwrap()
        .into_iter()
        .map(|row| row.role)
        .collect();
    roles.sort();
    roles
}

#[test]
fn a_root_to_all_queues_an_activation_for_each_budgeted_role_but_its_writer() {
    let (store, _) = store();
    let store = store.with_routing(activating_routing());
    let root = store.new_post(&note("surveyor", "all")).unwrap().id;
    // switchyard is queued though not subscribed; flywheel, with no
    // budget, is not started by a role; the writer is not.
    assert_eq!(queued(&store), names(&["switchyard"]));
    // A reply starts the subscriber it names.
    store
        .new_post_tagged(&reply("design", root), &names(&["surveyor"]))
        .unwrap();
    assert_eq!(queued(&store), names(&["surveyor", "switchyard"]));
}

#[test]
fn the_owners_root_to_all_queues_an_activation_for_every_role_including_an_unbudgeted_one() {
    let (store, _) = store();
    let store = store.with_routing(activating_routing());
    store.new_post(&note(OWNER, "all")).unwrap();
    assert_eq!(
        queued(&store),
        names(&["flywheel", "surveyor", "switchyard"])
    );
}

/// `routing()` with one more configured role.
fn routing_with(extra: &str) -> ParkRouting {
    let mut routing = routing();
    routing.roles.push(extra.to_string());
    routing
}

#[test]
fn an_unsubscribe_after_a_post_keeps_it_and_a_subscribe_after_it_does_not_add_it() {
    let (store, clock) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    store.subscribe_topic(root, "design").unwrap();
    clock.advance(Duration::from_secs(10));
    let before = store.new_post(&reply("surveyor", root)).unwrap().id;
    clock.advance(Duration::from_secs(10));
    store.unsubscribe_topic(root, "design").unwrap();
    store.subscribe_topic(root, "flywheel").unwrap();
    // Even a post at the same instant as the subscribe is not flywheel's.
    assert!(gets(&store, "design").contains(&before));
    assert!(!gets(&store, "flywheel").contains(&before));
}

#[test]
fn a_post_that_tags_a_name_is_for_it_though_it_unsubscribes_after() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let tagging = store
        .new_post_tagged(&reply("surveyor", root), &names(&["design"]))
        .unwrap()
        .id;
    store.unsubscribe_topic(root, "design").unwrap();
    assert!(gets(&store, "design").contains(&tagging));
}

#[test]
fn a_role_configured_after_a_broadcast_gets_no_backlog_of_it() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "all")).unwrap().id;
    let report = store
        .new_post(&NewPost {
            kind: PostKind::Post,
            ..note("surveyor", "all")
        })
        .unwrap()
        .id;
    assert_eq!(gets(&store, "design"), [root, report]);
    let store = store.with_routing(routing_with("newcomer"));
    assert_eq!(gets(&store, "design"), [root, report]);
    assert_eq!(gets(&store, "newcomer"), Vec::<i64>::new());
    // A lane, no configured role, still gets it.
    assert_eq!(gets(&store, "lane-t-1"), [root, report]);
}

#[test]
fn the_migration_records_a_threads_posts_for_its_subscribers_tags_and_copies() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    let post = store.new_post(&reply("surveyor", root)).unwrap().id;
    let broadcast = store
        .new_post(&NewPost {
            kind: PostKind::Post,
            ..note("surveyor", "all")
        })
        .unwrap()
        .id;
    store
        .conn
        .execute(
            "UPDATE posts SET tags = '[\"flywheel\"]', cc = '[\"design\"]' WHERE id = ?1",
            [post],
        )
        .unwrap();
    store
        .conn
        .execute_batch("DROP TABLE post_recipients")
        .unwrap();
    let (_, sql) = crate::store::MIGRATIONS
        .iter()
        .find(|(name, _)| *name == "202612161200_post_recipients")
        .unwrap();
    store.conn.execute_batch(sql).unwrap();
    let recorded = |post: i64| -> Vec<String> {
        let mut statement = store
            .conn
            .prepare("SELECT name FROM post_recipients WHERE post = ?1 ORDER BY name")
            .unwrap();
        statement
            .query_map([post], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        recorded(post),
        names(&["design", "flywheel", "surveyor", "switchyard"])
    );
    // A broadcast in no thread from before records nothing: every name has it.
    assert!(recorded(broadcast).is_empty());
    assert!(gets(&store, "newcomer").contains(&broadcast));
}

#[test]
fn a_root_to_a_name_stays_with_who_it_was_for_and_not_a_later_subscriber() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let root = store.new_post(&note("surveyor", "switchyard")).unwrap().id;
    // Recorded when written, so leaving does not take it back.
    store.unsubscribe_topic(root, "switchyard").unwrap();
    assert_eq!(gets(&store, "switchyard"), [root]);
    // A name that subscribes later does not get the post that started it.
    store.subscribe_topic(root, "design").unwrap();
    assert!(gets(&store, "design").is_empty());
}

#[test]
fn a_role_tagged_in_a_root_gets_it_and_one_configured_after_a_root_to_all_does_not() {
    let (store, _) = store();
    let store = store.with_routing(routing());
    let to_all = store.new_post(&note("surveyor", "all")).unwrap().id;
    let tagged = store
        .new_post_tagged(&note("surveyor", "switchyard"), &names(&["design"]))
        .unwrap()
        .id;
    assert_eq!(gets(&store, "design"), [to_all, tagged]);
    let store = store.with_routing(routing_with("newcomer"));
    assert!(gets(&store, "newcomer").is_empty());
}
