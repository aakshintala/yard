use super::super::tests::*;
use super::super::*;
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
    let direct = guessed(store, "flywheel");
    let (by_owner, owners) = file_by(store, direct, "owner.md", "owner");
    let (_, roles) = file_by(store, direct, "role.md", "flywheel");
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
    // Every file and ticket records the ordinary thread's root.
    assert_eq!(row(store, ROLE, &owners.to_string()).topic, Some(direct));
    assert_eq!(store.shelf_of_topic(direct).unwrap().len(), 3);
}

#[test]
fn a_ticket_filed_from_an_automatically_queued_direct_note_follows_its_thread() {
    let world = world("place-queued-direct");
    let store = activating(&world);
    open_work(&store, "kiln");
    let note = store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Please file a ticket.".into(),
        })
        .unwrap();
    let activation = store
        .activations(Some("flywheel"), None)
        .unwrap()
        .into_iter()
        .find(|a| a.subject == format!("post:{}", note.id))
        .unwrap();
    let store = store.with_activation(activation.id, "flywheel");
    let ticket = store
        .new_ticket_by(
            Some("flywheel"),
            &crate::store::NewTicket {
                github_issue: None,
                repo: "example/yard".into(),
                title: "From Direct".into(),
                body: String::new(),
                kind: crate::store::TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: crate::values::ids::Tier::Normal,
            },
        )
        .unwrap();
    assert_eq!(refs(&store, ROLE), [ticket.id.to_string()]);
    store.place_topic(note.id, Some("kiln"), "owner").unwrap();
    assert!(refs(&store, ROLE).is_empty());
    assert_eq!(refs(&store, KILN), [ticket.id.to_string()]);
    assert_eq!(
        store.shelf_of_topic(note.id).unwrap()[0].reference,
        ticket.id.to_string()
    );
}

#[test]
fn a_moved_thread_takes_its_rows() {
    let world = world("place-move");
    let store = &world.store;
    open_work(store, "kiln");
    let top = guessed(store, "flywheel");
    let (_, first) = file_by(store, top, "first.md", "owner");
    let (_, second) = file_by(store, top, "second.md", "flywheel");
    let ticket = filed_by(&world, &format!("post:{top}"), "From Direct");
    let (first, second, ticket) = (first.to_string(), second.to_string(), ticket.id.to_string());
    let pinned = row(store, ROLE, &first);
    let pinned = store.pin_shelf_item(pinned.id, true, "owner").unwrap();
    // The channel has the second file already, and the ticket's thread has a
    // row on General too.
    let has = put(store, KILN, &second, top);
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
