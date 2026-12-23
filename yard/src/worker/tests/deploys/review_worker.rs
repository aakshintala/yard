//! A whole deploy with a review worker beside the two lane hosts
//! (docs/design/worker.md, 9a): on yardd's host, on a lane host, and one that
//! does not come back. It has no helper of its own: its services are those of
//! the host it runs on, so it has that host's build.

use super::*;
use crate::store::NewToken;

const TOKEN: &str = "yard_worker_review-token-for-the-deploy-test";

/// Turn trust on, and start the review worker on the host `on`.
fn review_worker(world: &World, on: &'static str) -> TempDir {
    world.store.trust_reviews("admin").unwrap();
    let token = NewToken {
        identity: REVIEW_WORKER.to_string(),
        hash: crate::service::actor::hash(TOKEN),
        scope: serde_json::json!({"review": true}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&token, "admin").unwrap();
    let dir = temp_dir("deploy-review");
    let mut config = worker_config(&dir, &world.yardd.addr, TOKEN);
    config.host = REVIEW_WORKER.to_string();
    config.review = true;
    let mut worker = Worker::new(config).unwrap();
    worker.backoff_min = Duration::from_millis(10);
    worker.backoff_max = Duration::from_millis(50);
    let worker = Arc::new(worker);
    {
        let mut builds = world.builds.lock().unwrap();
        builds.review = Some((worker.clone(), on));
        builds.set_versions();
    }
    std::thread::spawn(move || drop(worker.run()));
    dir
}

/// A deploy of [`NEW`] whose hosts are the config's and the review worker.
fn begin(world: &World) -> Deploy {
    let mut hosts: Vec<String> = world.config.hosts.keys().cloned().collect();
    hosts.push(REVIEW_WORKER.to_string());
    let deploy = world.store.begin_deploy(NEW, &hosts).unwrap();
    deploy.unwrap()
}

fn deploys_with_the_review_worker_on(name: &str, on: &'static str) {
    let mut world = world(name, None);
    let _dir = review_worker(&world, on);
    let lanes = world.lanes();
    world.wait_for(&[REVIEW_WORKER]);
    begin(&world);
    world.drive("the workers step", |world| {
        world.step() == Some(DeployStep::Workers)
    });
    // The drain keeps it among the deploy's hosts.
    let running = world.store.deploy().unwrap().unwrap();
    assert!(running.caps.contains_key(REVIEW_WORKER));
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("done"));
    world.wait_for(&[HOSTS[0], HOSTS[1], REVIEW_WORKER]);
    for lane in &lanes {
        assert_eq!(lane.installed(), NEW);
    }
    world.assert_caps_are_back();
}

#[test]
fn a_deploy_takes_a_review_worker_on_yardds_host_to_the_new_build() {
    deploys_with_the_review_worker_on("deploy-review-own", OWN_HOST);
}

#[test]
fn a_deploy_takes_a_review_worker_on_a_lane_host_to_the_new_build() {
    deploys_with_the_review_worker_on("deploy-review-lane", HOSTS[0]);
}

#[test]
fn a_review_worker_that_does_not_come_back_has_every_host_put_back() {
    let mut world = world("deploy-review-gone", Some(REVIEW_WORKER));
    let _dir = review_worker(&world, HOSTS[0]);
    let lanes = world.lanes();
    world.wait_for(&[REVIEW_WORKER]);
    begin(&world);
    world.drive("both lane hosts to be back on the new build", |world| {
        world.step() == Some(DeployStep::Workers)
            && HOSTS.iter().all(|host| world.yardd.connected(host))
            && lanes.iter().all(|lane| lane.installed() == NEW)
    });
    for _ in 0..20 {
        world.turn();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!world.yardd.connected(REVIEW_WORKER));
    assert_eq!(world.store.deploy().unwrap().unwrap().ending, None);
    world.clock.advance(Duration::from_secs(5 * 60));
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("rolled back"));
    world.wait_for(&[HOSTS[0], HOSTS[1], REVIEW_WORKER]);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    for lane in &lanes {
        assert_eq!(lane.installed(), OLD);
    }
    world.assert_caps_are_back();
}
