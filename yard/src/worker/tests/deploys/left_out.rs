//! A host left out of a deploy, when it connects after it.

use super::*;

#[test]
fn a_host_left_out_is_sent_a_token_after_own_repo_goes_in_a_reload() {
    let mut world = world("deploy-without-reload", None);
    let own = world.serve_two();
    let _first = world.lane(HOSTS[0], Host::on(OLD, None));
    world.wait_for(&HOSTS[..1]);
    world.begin(&HOSTS[1..]);
    // The listener's config is reloaded without the key while the deploy runs.
    let mut reloaded = (*world.yardd.config.get()).clone();
    reloaded.repos = world.config.repos.clone();
    reloaded.service.own_repo = None;
    world.yardd.config.replace(reloaded, toml::Table::new());
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));

    let second = world.lane(HOSTS[1], Host::on(OLD, None));
    world.wait_for(&HOSTS);
    assert_eq!(second.installed(), NEW);
    let asked = world.yardd.shared.helpers.asked_for();
    assert_eq!(asked, Some(own));
}
