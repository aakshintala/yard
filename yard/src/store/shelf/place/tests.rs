use super::super::tests::*;
use super::super::*;
use crate::store::migrate::DIRECT_SHELF_FILL;
use crate::store::{NewPost, PostKind, ShelfKind};

const ROLE: ShelfPlace<'static> = ShelfPlace::Direct("flywheel");
const KILN: ShelfPlace<'static> = ShelfPlace::Work("kiln");

/// A thread the Direct view of `role` shows by its subscribers: in no
/// channel and no standing topic.
fn guessed(store: &Store, role: &str) -> i64 {
    let root = thread(store, None);
    store.subscribe(root, "owner").unwrap();
    store.subscribe(root, role).unwrap();
    root
}

/// A reply by `by` in the thread of `root` carrying a new file `name`.
fn file_by(store: &Store, root: i64, name: &str, by: &str) -> (i64, i64) {
    let file = store.add_file(name, b"# a", by, &limits()).unwrap();
    let post = NewPost {
        sender: by.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "See this.".to_string(),
    };
    let post = store
        .new_post_files(&post, &[], &[file.id], by, None)
        .unwrap();
    (post.id, file.id)
}

/// The refs on the shelf `place`, oldest first.
fn refs(store: &Store, place: ShelfPlace<'_>) -> Vec<String> {
    let shelf = store.shelf(place).unwrap();
    shelf.into_iter().map(|item| item.reference).collect()
}

fn row(store: &Store, place: ShelfPlace<'_>, reference: &str) -> ShelfItem {
    let shelf = store.shelf(place).unwrap();
    let found = shelf.iter().find(|item| item.reference == reference);
    found
        .unwrap_or_else(|| panic!("{reference} in {shelf:?}"))
        .clone()
}

/// A row for `reference` on `place` from the thread `topic`.
fn put(store: &Store, place: ShelfPlace<'_>, reference: &str, topic: i64) -> i64 {
    store
        .shelve(
            place,
            ShelfKind::File,
            reference,
            reference,
            "owner",
            Some(topic),
        )
        .unwrap();
    row(store, place, reference).id
}

fn everything(store: &Store) -> Vec<ShelfItem> {
    store.rows_where("1", []).unwrap()
}

#[test]
fn a_direct_file_and_ticket_are_on_the_roles_shelf_and_no_other() {
    let world = world("place-direct");
    let store = &world.store;
    open_work(store, "kiln");
    let standing = store.open_standing_topic("flywheel").unwrap();
    store.open_standing_topic("design").unwrap();
    let (by_owner, owners) = file_by(store, standing, "owner.md", "owner");
    let (_, roles) = file_by(store, standing, "role.md", "flywheel");
    let guess = guessed(store, "flywheel");
    let (_, guessed_file) = file_by(store, guess, "guess.md", "flywheel");
    let ticket = filed_by(&world, &format!("post:{by_owner}"), "From Direct");

    let expected = [
        owners.to_string(),
        roles.to_string(),
        guessed_file.to_string(),
        ticket.id.to_string(),
    ];
    assert_eq!(refs(store, ROLE), expected);
    assert_eq!(everything(store).len(), 4);
    assert_eq!(row(store, ROLE, &roles.to_string()).by, "flywheel");
    // The row's topic is the message's own thread, and the conversation's
    // read lists it.
    assert_eq!(row(store, ROLE, &owners.to_string()).topic, Some(by_owner));
    assert_eq!(store.shelf_of_topic(standing).unwrap().len(), 3);
}

#[test]
fn a_moved_thread_takes_its_rows() {
    let world = world("place-move");
    let store = &world.store;
    open_work(store, "kiln");
    let standing = store.open_standing_topic("flywheel").unwrap();
    let (top, first) = file_by(store, standing, "first.md", "owner");
    let (_, second) = file_by(store, top, "second.md", "flywheel");
    let ticket = filed_by(&world, &format!("post:{top}"), "From Direct");
    let (first, second, ticket) = (first.to_string(), second.to_string(), ticket.id.to_string());
    let pinned = row(store, ROLE, &first);
    let pinned = store.pin_shelf_item(pinned.id, true, "owner").unwrap();
    // The channel has the second file already, and the ticket's thread has a
    // row on General too.
    let has = put(store, KILN, &second, standing);
    put(store, ShelfPlace::General, &ticket, top);

    store.place_topic(top, Some("kiln"), "owner").unwrap();
    assert!(refs(store, ROLE).is_empty());
    assert!(refs(store, ShelfPlace::General).is_empty());
    let mut held = refs(store, KILN);
    held.sort();
    let mut expected = vec![first.clone(), second.clone(), ticket.clone()];
    expected.sort();
    assert_eq!(held, expected);
    let moved = row(store, KILN, &first);
    assert_eq!(
        moved,
        ShelfItem {
            work: Some("kiln".to_string()),
            direct: None,
            ..pinned
        }
    );
    assert_eq!(row(store, KILN, &second).id, has);

    // Moving it again changes nothing.
    let before = everything(store);
    store.move_topic_shelf(top).unwrap();
    assert!(store.place_topic(top, Some("kiln"), "owner").is_err());
    assert_eq!(everything(store), before);

    // Back to no channel, it gets its place in Direct again.
    store.place_topic(top, None, "owner").unwrap();
    assert!(refs(store, KILN).iter().all(|held| *held == second));
    assert_eq!(row(store, ROLE, &first).pinned_by.as_deref(), Some("owner"));
}

#[test]
fn the_row_that_stays_takes_a_pin_it_lacks() {
    let world = world("place-merge");
    let store = &world.store;
    let clock = &world.clock;
    open_work(store, "kiln");
    open_work(store, "glaze");
    let root = thread(store, Some("kiln"));
    let later = |by: &str, id: i64| {
        clock.advance(std::time::Duration::from_secs(1));
        store.pin_shelf_item(id, true, by).unwrap()
    };
    let glaze = ShelfPlace::Work("glaze");

    // Only the incoming row pinned, only the staying one, both.
    let stays_a = put(store, glaze, "1", root);
    let incoming = put(store, KILN, "1", root);
    let incoming_pin = later("design", incoming);
    let stays_b = put(store, glaze, "2", root);
    let own_pin = later("owner", stays_b);
    put(store, KILN, "2", root);
    let stays_c = put(store, glaze, "3", root);
    let kept = later("owner", stays_c);
    let other = put(store, KILN, "3", root);
    later("design", other);
    // Incoming rows only: the oldest stays. Unpinned, it takes the earliest
    // of the others' pins.
    let oldest = put(store, ShelfPlace::General, "4", root);
    clock.advance(std::time::Duration::from_secs(1));
    let newer = put(store, KILN, "4", root);
    let newest = put(store, ROLE, "4", root);
    let first_pin = later("design", newest);
    later("owner", newer);
    // Two incoming rows, neither pinned.
    let plain = put(store, ShelfPlace::General, "5", root);
    clock.advance(std::time::Duration::from_secs(1));
    put(store, KILN, "5", root);

    store.place_topic(root, Some("glaze"), "owner").unwrap();
    assert_eq!(everything(store).len(), 5);
    assert_eq!(row(store, glaze, "5").id, plain);
    for (reference, id, pin) in [
        ("1", stays_a, &incoming_pin),
        ("2", stays_b, &own_pin),
        ("3", stays_c, &kept),
        ("4", oldest, &first_pin),
    ] {
        let item = row(store, glaze, reference);
        assert_eq!(item.id, id, "{reference}");
        assert_eq!(item.pinned_by, pin.pinned_by, "{reference}");
        assert_eq!(item.pinned_at, pin.pinned_at, "{reference}");
    }
    let before = everything(store);
    store.move_topic_shelf(root).unwrap();
    assert_eq!(everything(store), before);
}

#[test]
fn another_role_subscribing_changes_no_shelf() {
    let world = world("place-subscribe");
    let store = &world.store;
    let root = guessed(store, "flywheel");
    file_by(store, root, "plan.md", "owner");
    let before = everything(store);
    store.subscribe(root, "design").unwrap();
    assert_eq!(everything(store), before);
    // What is added later goes where the thread is then.
    let (_, later) = file_by(store, root, "later.md", "owner");
    assert_eq!(refs(store, ShelfPlace::General), [later.to_string()]);
    assert_eq!(refs(store, ROLE).len(), 1);
}

#[test]
fn the_migration_fills_direct_shelves_once() {
    let world = world("place-migrate");
    let store = &world.store;
    open_work(store, "kiln");
    let standing = store.open_standing_topic("flywheel").unwrap();
    let (top, standing_file) = file_by(store, standing, "standing.md", "owner");
    let ticket = filed_by(&world, &format!("post:{top}"), "From Direct");
    let guess = guessed(store, "flywheel");
    let (_, moved) = file_by(store, guess, "moved.md", "flywheel");
    let (_, both) = file_by(store, guess, "both.md", "owner");
    // A role that is configured no longer, known by its standing topic.
    let old = store.open_standing_topic("retired").unwrap();
    let (_, old_file) = file_by(store, old, "old.md", "retired");
    let old_guess = guessed(store, "retired");
    let (_, old_guessed) = file_by(store, old_guess, "old-guess.md", "owner");
    let general = thread(store, None);
    let (_, stays) = file_by(store, general, "general.md", "owner");
    let channel = thread(store, Some("kiln"));
    file_by(store, channel, "channel.md", "owner");
    let channel_rows = store.shelf(KILN).unwrap();

    // As it was before: nothing in Direct, and General rows from threads a
    // Direct view shows.
    store
        .conn
        .execute("DELETE FROM shelf_items WHERE direct IS NOT NULL", [])
        .unwrap();
    let [moved, both, standing_file, old_file, old_guessed, stays] =
        [moved, both, standing_file, old_file, old_guessed, stays].map(|file| file.to_string());
    let general_row = put(store, ShelfPlace::General, &moved, guess);
    let pin = store.pin_shelf_item(general_row, true, "owner").unwrap();
    let twice = put(store, ShelfPlace::General, &both, guess);
    let twice_pin = store.pin_shelf_item(twice, true, "design").unwrap();
    let own = put(store, ROLE, &both, guess);
    let hand = ShelfPut::Link {
        url: "https://example.com/a".to_string(),
        title: "A".to_string(),
    };
    let hand = store.put_on_shelf(None, &hand, "owner").unwrap();

    let run = || {
        store
            .conn
            .execute(
                "DELETE FROM migrations WHERE name = ?1",
                [DIRECT_SHELF_FILL],
            )
            .unwrap();
        store.migrate().unwrap();
        everything(store)
    };
    let first = run();

    let general_refs = refs(store, ShelfPlace::General);
    assert_eq!(general_refs, [stays, hand.reference.clone()]);
    assert_eq!(store.shelf(KILN).unwrap(), channel_rows);
    let row_moved = row(store, ROLE, &moved);
    assert_eq!(row_moved.id, general_row);
    assert_eq!(row_moved.pinned_at, pin.pinned_at);
    let row_both = row(store, ROLE, &both);
    assert_eq!(row_both.id, own);
    assert_eq!(row_both.pinned_by, twice_pin.pinned_by);
    let mut held = refs(store, ROLE);
    held.sort();
    let mut expected = vec![moved, both, standing_file, ticket.id.to_string()];
    expected.sort();
    assert_eq!(held, expected);
    assert_eq!(
        refs(store, ShelfPlace::Direct("retired")),
        [old_file, old_guessed]
    );
    let filed = row(store, ROLE, &ticket.id.to_string());
    assert_eq!(
        (filed.by.as_str(), filed.at),
        ("flywheel", ticket.created_at)
    );

    assert_eq!(run(), first);
}

/// The start `yardd` makes: the migration runs inside `open_configured`, and
/// knows a configured role that is no default and has no standing topic.
#[test]
fn the_migration_at_start_knows_the_configured_roles() {
    const GLAZER: ShelfPlace<'static> = ShelfPlace::Direct("glazer");
    let world = world("place-start");
    let store = &world.store;
    // This store has no config, so the role's thread is on General's shelf,
    // as it was before Direct had one.
    let root = guessed(store, "glazer");
    let (post, moved) = file_by(store, root, "moved.md", "owner");
    let (_, filled) = file_by(store, root, "filled.md", "glazer");
    let ticket = filed_by(&world, &format!("post:{post}"), "From Direct");
    let ticket = ticket.id.to_string();
    let [moved, filled] = [moved, filled].map(|file| file.to_string());
    let general_row = row(store, ShelfPlace::General, &moved).id;
    let pin = store.pin_shelf_item(general_row, true, "owner").unwrap();
    store
        .conn
        .execute(
            "DELETE FROM shelf_items WHERE ref IN (?1, ?2)",
            [&filled, &ticket],
        )
        .unwrap();
    store
        .conn
        .execute(
            "DELETE FROM migrations WHERE name = ?1",
            [DIRECT_SHELF_FILL],
        )
        .unwrap();

    let text = crate::config::testing::full("yard.db") + "\n[roles.glazer]\n";
    let mut config = crate::config::testing::parse(&text, &world.dir).unwrap();
    config.database = world.dir.join("yard.db");
    config.service.backup_dir = world.dir.join("backups");
    assert!(!store.is_role("glazer"));
    assert_eq!(store.standing_topic("glazer").unwrap(), None);

    let opened = Store::open_configured(&config, world.clock.clone()).unwrap();
    assert!(refs(&opened, ShelfPlace::General).is_empty());
    let mut held = refs(&opened, GLAZER);
    held.sort();
    let mut expected = vec![moved.clone(), filled, ticket];
    expected.sort();
    assert_eq!(held, expected);
    let kept = row(&opened, GLAZER, &moved);
    assert_eq!((kept.id, kept.pinned_at), (general_row, pin.pinned_at));

    let before = everything(&opened);
    drop(opened);
    let again = Store::open_configured(&config, world.clock.clone()).unwrap();
    assert_eq!(everything(&again), before);
}
