use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::{
    Activating, FileLimits, NewPost, NewTicket, NewWork, PostKind, Subject, TicketKind,
};
use crate::types::Tier;

pub(super) struct World {
    pub(super) dir: PathBuf,
    pub(super) store: Store,
    pub(super) clock: Arc<FakeClock>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn world(name: &str) -> World {
    let dir = crate::testing::temp_path(&format!("shelf-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&dir.join("yard.db"), clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::team());
    World { dir, store, clock }
}

/// A store on `world`'s database where the flywheel takes activations.
pub(super) fn activating(world: &World) -> Store {
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        "flywheel".to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_minutes: 60,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    Store::open(&world.dir.join("yard.db"), world.clock.clone())
        .unwrap()
        .with_routing(routing)
}

pub(super) fn limits() -> FileLimits {
    FileLimits {
        floor_bytes: 0,
        ..FileLimits::default()
    }
}

pub(super) fn open_work(store: &Store, slug: &str) {
    store
        .open_work(&NewWork {
            slug: slug.to_string(),
            name: format!("The {slug}"),
            scope: "Things.".to_string(),
            keeper: None,
            by: "owner".to_string(),
        })
        .unwrap();
}

pub(super) fn note(body: &str, reply_to: Option<i64>) -> NewPost {
    NewPost {
        sender: "owner".to_string(),
        addressee: reply_to.is_none().then(|| "all".to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to,
        body: body.to_string(),
    }
}

/// A thread's root, in the channel `work` or, with none, in General.
pub(super) fn thread(store: &Store, work: Option<&str>) -> i64 {
    store
        .new_post_with(&note("A thread.", None), &[], (work, None), None)
        .unwrap()
        .id
}

/// A reply in the thread of root `root` carrying a new file `name`.
pub(super) fn reply_with_file(store: &Store, root: i64, name: &str) -> (i64, i64) {
    let file = store.add_file(name, b"# a", "owner", &limits()).unwrap();
    let post = store
        .new_post_files(
            &note("See this.", Some(root)),
            &[],
            &[file.id],
            "owner",
            None,
        )
        .unwrap();
    (post.id, file.id)
}

fn new_ticket(title: &str) -> NewTicket {
    NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    }
}

/// A ticket filed by a flywheel activation of `subject`.
pub(super) fn filed_by(world: &World, subject: &str, title: &str) -> Ticket {
    let store = activating(world);
    let subject = Subject::parse(subject).unwrap();
    let id = store
        .start_activation("flywheel", subject, "owner")
        .unwrap()
        .id;
    store
        .with_activation(id, "flywheel")
        .new_ticket_by(Some("flywheel"), &new_ticket(title))
        .unwrap()
}

#[test]
fn a_file_put_on_a_post_goes_on_its_threads_channel_shelf() {
    let world = world("file");
    let store = &world.store;
    open_work(store, "kiln");
    let root = thread(store, Some("kiln"));
    let (_, file) = reply_with_file(store, root, "plan.md");
    let shelf = store.shelf(Some("kiln")).unwrap();
    assert_eq!(shelf.len(), 1, "{shelf:?}");
    let item = &shelf[0];
    assert_eq!(item.work.as_deref(), Some("kiln"));
    assert_eq!(item.kind, ShelfKind::File);
    assert_eq!(item.reference, file.to_string());
    assert_eq!(item.title, "plan.md");
    assert_eq!(item.by, "owner");
    assert_eq!(item.at, Timestamp(1_000_000));
    assert_eq!(item.topic, Some(root));
    assert_eq!((item.pinned_by.as_ref(), item.pinned_at), (None, None));
    assert!(store.shelf(None).unwrap().is_empty());
    assert_eq!(store.shelf_of_topic(root).unwrap(), shelf);

    // A thread in no channel puts its files on General's shelf.
    let general = thread(store, None);
    reply_with_file(store, general, "notes.md");
    let shelf = store.shelf(None).unwrap();
    assert_eq!(shelf.len(), 1, "{shelf:?}");
    assert_eq!(
        (shelf[0].work.as_ref(), shelf[0].topic),
        (None, Some(general))
    );
}

#[test]
fn a_post_without_files_shelves_nothing_and_direct_nothing_on_general() {
    let world = world("direct");
    let store = &world.store;
    let root = thread(store, None);
    store.new_post(&note("Only words.", Some(root))).unwrap();
    let direct_root = store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            ..note("A note.", None)
        })
        .unwrap()
        .id;
    reply_with_file(store, direct_root, "direct.md");
    assert!(store.shelf(None).unwrap().is_empty());
    let direct = store.shelf(ShelfPlace::Direct("flywheel")).unwrap();
    assert_eq!(store.shelf_of_topic(direct_root).unwrap(), direct);
    assert_eq!(direct.len(), 1, "{direct:?}");
}

#[test]
fn a_ticket_filed_from_a_thread_goes_on_its_channel_shelf() {
    let world = world("ticket");
    let store = &world.store;
    open_work(store, "kiln");
    let root = thread(store, Some("kiln"));
    let ticket = filed_by(&world, &format!("topic:{root}"), "Fire the kiln");
    let shelf = store.shelf(Some("kiln")).unwrap();
    assert_eq!(shelf.len(), 1, "{shelf:?}");
    let item = &shelf[0];
    assert_eq!(item.kind, ShelfKind::Ticket);
    assert_eq!(item.reference, ticket.id.to_string());
    assert_eq!(item.title, "Fire the kiln");
    assert_eq!(item.by, "flywheel");
    assert_eq!(item.topic, Some(root));
    assert_eq!(
        store.shelves_of_ticket(ticket.id).unwrap(),
        vec![(Some("kiln".to_string()), None)]
    );

    // Filed from a reply, it is shelved under the reply's thread.
    let general = thread(store, None);
    let reply = store.new_post(&note("A reply.", Some(general))).unwrap().id;
    let from_post = filed_by(&world, &format!("post:{reply}"), "From a reply");
    let shelf = store.shelf(None).unwrap();
    assert_eq!(shelf.len(), 1, "{shelf:?}");
    assert_eq!(shelf[0].reference, from_post.id.to_string());
    assert_eq!(shelf[0].topic, Some(general));
}

#[test]
fn a_ticket_filed_from_no_thread_is_on_no_shelf() {
    let world = world("no-thread");
    let store = &world.store;
    let plain = store.new_ticket(&new_ticket("By hand")).unwrap();
    let improve = filed_by(&world, "improve", "From an improve run");
    for ticket in [plain.id, improve.id] {
        assert!(store.shelves_of_ticket(ticket).unwrap().is_empty());
    }
    assert!(store.shelf(None).unwrap().is_empty());
}

#[test]
fn a_shelf_holds_one_row_per_ref_and_a_ref_may_be_on_many_shelves() {
    let world = world("unique");
    let store = &world.store;
    open_work(store, "kiln");
    for work in [None, None, Some("kiln"), Some("kiln")] {
        store
            .shelve(work, ShelfKind::Ticket, "t-9", "Nine", "owner", None)
            .unwrap();
    }
    assert_eq!(store.shelf(None).unwrap().len(), 1);
    assert_eq!(store.shelf(Some("kiln")).unwrap().len(), 1);
    assert_eq!(
        store.shelves_of_ticket(TicketId(9)).unwrap(),
        vec![(None, None), (Some("kiln".to_string()), None)]
    );
}

#[test]
fn a_direct_shelf_is_its_own_shelf_and_never_reads_as_generals() {
    let world = world("direct");
    let store = &world.store;
    open_work(store, "kiln");
    let ticket = store.new_ticket(&new_ticket("Fire the kiln")).unwrap();
    let put = ShelfPut::Ticket(ticket.id.to_string());
    let lead = ShelfPlace::Direct("lead");
    let item = store.put_on_shelf(lead, &put, "owner").unwrap();
    assert_eq!((item.work, item.direct), (None, Some("lead".to_string())));
    assert!(store.shelf(None).unwrap().is_empty());
    assert!(store.shelf(Some("kiln")).unwrap().is_empty());
    assert!(store.shelf(Some("lead")).unwrap().is_empty());
    assert!(store.shelf(ShelfPlace::Direct("scout")).unwrap().is_empty());
    // One row per shelf and ref; General and another role take the same ref.
    assert_eq!(
        code(store.put_on_shelf(lead, &put, "owner").unwrap_err()),
        "duplicate"
    );
    store.put_on_shelf(None, &put, "owner").unwrap();
    store
        .put_on_shelf(ShelfPlace::Direct("scout"), &put, "owner")
        .unwrap();
    assert_eq!(store.shelf(None).unwrap().len(), 1);
    assert_eq!(store.shelf(lead).unwrap().len(), 1);
    assert_eq!(
        store.shelves_of_ticket(ticket.id).unwrap(),
        vec![
            (None, Some("lead".to_string())),
            (None, None),
            (None, Some("scout".to_string())),
        ]
    );
    // A row never has both a channel and a role.
    let both = store.conn.execute(
        "UPDATE shelf_items SET work = 'kiln' WHERE direct = 'lead'",
        [],
    );
    assert!(both.is_err(), "{both:?}");
}

fn code(error: StoreError) -> &'static str {
    match error {
        StoreError::Shelf { code, .. } => code,
        error => panic!("not a shelf refusal: {error}"),
    }
}

fn link(url: &str, title: &str) -> ShelfPut {
    ShelfPut::Link {
        url: url.to_string(),
        title: title.to_string(),
    }
}

#[test]
fn a_ticket_or_a_link_is_put_on_a_shelf_once() {
    let world = world("put");
    let store = &world.store;
    open_work(store, "kiln");
    let ticket = store.new_ticket(&new_ticket("Fire the kiln")).unwrap();
    let put = ShelfPut::Ticket(ticket.id.to_string());
    let item = store.put_on_shelf(Some("kiln"), &put, "flywheel").unwrap();
    assert_eq!(item.kind, ShelfKind::Ticket);
    assert_eq!(item.reference, ticket.id.to_string());
    assert_eq!(item.title, "Fire the kiln");
    assert_eq!(item.by, "flywheel");
    assert_eq!(item.topic, None);
    let url = link("https://example.com/glaze", "Glazes");
    let item = store.put_on_shelf(None, &url, "owner").unwrap();
    assert_eq!(
        (item.kind, item.work, item.title.as_str()),
        (ShelfKind::Link, None, "Glazes")
    );
    // One row per shelf and ref; another shelf takes the same ref.
    assert_eq!(
        code(store.put_on_shelf(Some("kiln"), &put, "owner").unwrap_err()),
        "duplicate"
    );
    assert_eq!(
        code(store.put_on_shelf(None, &url, "owner").unwrap_err()),
        "duplicate"
    );
    store.put_on_shelf(None, &put, "owner").unwrap();
    assert_eq!(store.shelf(None).unwrap().len(), 2);
}

#[test]
fn a_put_is_refused_for_an_unknown_ticket_a_bad_url_a_blank_title_or_slug() {
    let world = world("put-refused");
    let store = &world.store;
    for (work, put, want) in [
        (None, ShelfPut::Ticket("t-404".to_string()), "ref"),
        (None, ShelfPut::Ticket("404".to_string()), "ref"),
        (None, link("ftp://example.com/x", "X"), "ref"),
        (None, link("javascript:alert(1)", "X"), "ref"),
        (None, link("https://", "X"), "ref"),
        (None, link("https://?x", "X"), "ref"),
        (None, link("https://#fragment", "X"), "ref"),
        (None, link("https://[invalid", "X"), "ref"),
        (None, link("https://:443", "X"), "ref"),
        (None, link("ftp://example.com", ""), "title"),
        (None, link("https://example.com/a b", "X"), "ref"),
        (None, link("https://example.com", " "), "title"),
        (None, link("https://example.com", ""), "title"),
        (Some("nowhere"), link("https://example.com", "X"), "work"),
    ] {
        assert_eq!(
            code(store.put_on_shelf(work, &put, "owner").unwrap_err()),
            want,
            "{put:?}"
        );
    }
    assert!(store.shelf(None).unwrap().is_empty());
    store
        .put_on_shelf(None, &link("HTTP://example.com", "Upper"), "owner")
        .unwrap();
}

#[test]
fn pinning_and_unpinning_are_idempotent_and_removing_takes_the_row() {
    let world = world("pin");
    let store = &world.store;
    let id = store
        .put_on_shelf(None, &link("https://example.com", "Ex"), "owner")
        .unwrap()
        .id;
    let pinned = store.pin_shelf_item(id, true, "flywheel").unwrap();
    assert_eq!(pinned.pinned_by.as_deref(), Some("flywheel"));
    assert!(pinned.pinned_at.is_some());
    world.clock.advance(std::time::Duration::from_secs(60));
    let again = store.pin_shelf_item(id, true, "owner").unwrap();
    assert_eq!(again, pinned, "a second pin keeps the first");
    let unpinned = store.pin_shelf_item(id, false, "owner").unwrap();
    assert_eq!((unpinned.pinned_by, unpinned.pinned_at), (None, None));
    store.pin_shelf_item(id, false, "owner").unwrap();
    let removed = store.remove_shelf_item(id).unwrap();
    assert_eq!(removed.id, id);
    assert!(store.shelf(None).unwrap().is_empty());
    for result in [
        store.remove_shelf_item(id),
        store.pin_shelf_item(id, true, "owner"),
        store.shelf_item(id),
    ] {
        assert_eq!(code(result.unwrap_err()), "missing");
    }
}

fn handle(db: &std::path::Path, clock: &Arc<FakeClock>) -> Store {
    Store::open(db, clock.clone()).unwrap()
}

/// Six connections put one URL at once: one wins and the rest are told
/// `duplicate`, never a database error.
#[test]
fn a_racing_put_of_one_url_has_one_winner_and_the_rest_duplicate() {
    let world = world("race-put");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    for round in 0..10 {
        let url = format!("https://example.com/{round}");
        let barrier = std::sync::Barrier::new(6);
        let results: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        let store = handle(&db, &clock);
                        barrier.wait();
                        store.put_on_shelf(None, &link(&url, "X"), "owner")
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect()
        });
        let won = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(won, 1, "round {round}: {results:?}");
        for error in results.into_iter().filter_map(Result::err) {
            assert_eq!(code(error), "duplicate", "round {round}");
        }
    }
}

/// Six connections pin one item at once: every answer, and the row, carry
/// the one first pin.
#[test]
fn racing_pins_keep_the_one_first_pin() {
    let world = world("race-pin");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    for round in 0..10 {
        let id = world
            .store
            .put_on_shelf(
                None,
                &link(&format!("https://example.com/{round}"), "X"),
                "owner",
            )
            .unwrap()
            .id;
        let barrier = std::sync::Barrier::new(6);
        let items: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..6)
                .map(|n| {
                    let (barrier, db, clock) = (&barrier, &db, &clock);
                    scope.spawn(move || {
                        let store = handle(db, clock);
                        barrier.wait();
                        store.pin_shelf_item(id, true, &format!("role{n}")).unwrap()
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect()
        });
        let row = world.store.shelf_item(id).unwrap();
        for item in &items {
            assert_eq!(
                (&item.pinned_by, item.pinned_at),
                (&row.pinned_by, row.pinned_at),
                "round {round}"
            );
        }
        world.store.remove_shelf_item(id).unwrap();
    }
}
