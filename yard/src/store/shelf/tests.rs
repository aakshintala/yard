use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::{
    Activating, FileLimits, NewPost, NewTicket, NewWork, ParkRouting, PostKind, Subject, TicketKind,
};
use crate::types::Tier;

struct World {
    dir: PathBuf,
    store: Store,
    clock: Arc<FakeClock>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn world(name: &str) -> World {
    let dir = crate::testing::temp_path(&format!("shelf-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
    World { dir, store, clock }
}

/// A store on `world`'s database where the flywheel takes activations.
fn activating(world: &World) -> Store {
    let mut routing = ParkRouting::default();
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

fn limits() -> FileLimits {
    FileLimits {
        floor_bytes: 0,
        ..FileLimits::default()
    }
}

fn open_work(store: &Store, slug: &str) {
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

fn note(body: &str, reply_to: Option<i64>) -> NewPost {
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
fn thread(store: &Store, work: Option<&str>) -> i64 {
    store
        .new_post_with(&note("A thread.", None), &[], (work, None), None)
        .unwrap()
        .id
}

/// A reply in the thread of root `root` carrying a new file `name`.
fn reply_with_file(store: &Store, root: i64, name: &str) -> (i64, i64) {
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
fn filed_by(world: &World, subject: &str, title: &str) -> Ticket {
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
fn a_post_without_files_and_a_direct_conversation_shelve_nothing() {
    let world = world("direct");
    let store = &world.store;
    let root = thread(store, None);
    store.new_post(&note("Only words.", Some(root))).unwrap();
    let standing = store.open_standing_topic("flywheel").unwrap();
    reply_with_file(store, standing, "direct.md");
    assert!(store.shelf(None).unwrap().is_empty());
    assert!(store.shelf_of_topic(standing).unwrap().is_empty());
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
        vec![Some("kiln".to_string())]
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
        vec![None, Some("kiln".to_string())]
    );
}
