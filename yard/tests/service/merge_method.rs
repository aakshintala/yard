use super::*;

use yard::ports::github::MergeMethod;

/// A repo's `merge_method`, from `yard.toml` through the service's pass to
/// the merge the fake GitHub records, and again after a reload (t-653).
fn with_method(text: String, method: &str) -> String {
    text.replacen(
        "check = \"cargo test\"\n",
        &format!("check = \"cargo test\"\nmerge_method = \"{method}\"\n"),
        1,
    )
}

/// Take `ticket` from its first pass to its merge.
fn merge(world: &mut World, ticket: TicketId) {
    world.tick();
    pr_green(world, ticket);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(ticket), "after_merge.done");
}

fn methods(world: &World) -> Vec<MergeMethod> {
    let github = world.lanes.code_host.lock().unwrap();
    github.squashes().iter().map(|(_, s)| s.method).collect()
}

#[test]
fn a_repos_merge_method_reaches_the_merge_and_a_reload_changes_it() {
    let mut world = World::with("merge-method", |text| with_method(text, "merge"));
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    merge(&mut world, a);
    assert_eq!(methods(&world), [MergeMethod::Merge]);

    // `yard config reload` puts the file's new value in force: the next
    // ticket's pass merges by it.
    let text = std::fs::read_to_string(&world.config_path).unwrap();
    std::fs::write(
        &world.config_path,
        text.replace("merge_method = \"merge\"", "merge_method = \"squash\""),
    )
    .unwrap();
    let reloaded = Config::load(&world.config_path).unwrap();
    world.lanes.live.replace(reloaded, toml::Table::new());
    let b = world.ticket("b", TicketKind::Task);
    world.pending_ci();
    merge(&mut world, b);
    assert_eq!(methods(&world), [MergeMethod::Merge, MergeMethod::Squash]);
}
