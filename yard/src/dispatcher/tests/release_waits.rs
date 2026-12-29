//! `release:` commitments fire on the first release that holds a ticket's
//! merge.

use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::github::{GitHub, Release};
use crate::ports::{HeldBy, PortError};
use crate::store::{CommitmentState, PostFilter, PostKind};

const DAYS_MS: i64 = 2 * 24 * 60 * 60 * 1000;

struct Releases(Arc<Mutex<FakeCodeHost>>);

/// GitHub holds the listing of this repo's releases with a rate limit.
struct RateLimited;

impl Lanes for Releases {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn releases(&self, repo: &str) -> Result<Vec<Release>, ConductorError> {
        Ok(self.0.lock().unwrap().releases(repo)?)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, ConductorError> {
        Ok(self.0.lock().unwrap().commit_contains(repo, tag, commit)?)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn a_release_wait_fires_once_on_the_first_release_that_holds_the_merge() {
    let (config, _dir) = config("release-waits");
    let clock = Arc::new(FakeClock::new(Timestamp(10 * DAYS_MS)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes: Arc<dyn Lanes> = Arc::new(Releases(github.clone()));
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config.clone(), clock.clone(), lanes.clone(), shared).unwrap();
    let store = &dispatcher.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    let add = |role: &str, suffix: &str| {
        let trigger = format!("release:{ticket}{suffix}");
        store.add_commitment(role, &trigger, "go on", 20).unwrap();
    };
    add("scout", "");
    add("surveyor", ":prerelease");
    add("chief", ":nightly");
    let publish = |tag: &str, prerelease: bool, after: i64, commits: &[&str]| {
        let release = Release {
            tag: tag.to_string(),
            sha: commits.join(" "),
            prerelease,
            published_at: Some(Timestamp(10 * DAYS_MS + after)),
        };
        github.lock().unwrap().put_release(release, commits);
    };
    let told = |dispatcher: &Dispatcher, role: &str| -> Vec<String> {
        let filter = PostFilter {
            addressee: role,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        };
        let posts = dispatcher.store.read_posts(&filter).unwrap();
        let last = |body: &str| body.lines().last().unwrap().to_string();
        posts.iter().map(|post| last(&post.body)).collect()
    };
    let found = |tag: &str| {
        [format!(
            "release {tag} of example/widgets contains {ticket}"
        )]
    };

    // Not merged yet: nothing is read, so nothing fails.
    github.lock().unwrap().fail_workflow_reads(true);
    for _ in 0..3 {
        dispatcher.fire_release_waits();
    }
    github.lock().unwrap().fail_workflow_reads(false);
    store
        .append_event(ticket, "merge.done", &json!({"commit": "m1"}))
        .unwrap();
    // Published days before yard recorded the merge: still compared.
    publish("v1", false, -DAYS_MS, &["m0"]);
    publish("nightly-1", true, 1, &["m1"]);
    publish("v2-rc", true, 2, &["m1"]);
    publish("v2-old-branch", false, 3, &["m0"]);
    dispatcher.fire_release_waits();
    assert!(told(&dispatcher, "scout").is_empty());
    assert_eq!(told(&dispatcher, "surveyor"), found("v2-rc"));
    assert_eq!(told(&dispatcher, "chief"), found("nightly-1"));

    publish("v3", false, 5, &["m1"]);
    publish("v2", false, 4, &["m1"]);
    dispatcher.fire_release_waits();
    assert_eq!(told(&dispatcher, "scout"), found("v2"));

    // A restart finds nothing open.
    drop(dispatcher);
    let shared = Arc::new(Shared::new(1));
    let again = Dispatcher::new(config, clock, lanes, shared).unwrap();
    again.fire_release_waits();
    for role in ["scout", "surveyor", "chief"] {
        assert_eq!(told(&again, role).len(), 1, "{role}");
    }
}

#[test]
fn a_release_wait_counts_a_late_recorded_merge_a_moved_tag_and_a_prerelease_for_nightly() {
    let (config, _dir) = config("release-history");
    let clock = Arc::new(FakeClock::new(Timestamp(10 * DAYS_MS)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes = Arc::new(Releases(github.clone()));
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let store = &dispatcher.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    store
        .append_event(ticket, "merge.done", &json!({"commit": "m1"}))
        .unwrap();
    for (role, suffix) in [("scout", ""), ("chief", ":nightly")] {
        let trigger = format!("release:{ticket}{suffix}");
        store.add_commitment(role, &trigger, "go on", 20).unwrap();
    }
    let publish = |tag: &str, prerelease: bool, commit: &str| {
        let release = Release {
            tag: tag.to_string(),
            sha: commit.to_string(),
            prerelease,
            published_at: Some(Timestamp(DAYS_MS)),
        };
        github.lock().unwrap().put_release(release, &[commit]);
    };
    let fired = |role: &str| -> Vec<String> {
        let filter = PostFilter {
            addressee: role,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        };
        let posts = store.read_posts(&filter).unwrap();
        let last = |body: &str| body.lines().last().unwrap().to_string();
        posts.iter().map(|post| last(&post.body)).collect()
    };
    let found = |tag: &str| {
        [format!(
            "release {tag} of example/widgets contains {ticket}"
        )]
    };

    publish("stable", false, "m0");
    publish("v2-rc", true, "m1");
    dispatcher.fire_release_waits();
    assert!(fired("scout").is_empty());
    assert_eq!(fired("chief"), found("v2-rc"));

    // Published over a week before the merge was recorded, and its tag moved.
    publish("stable", false, "m1");
    dispatcher.fire_release_waits();
    assert_eq!(fired("scout"), found("stable"));
}

#[test]
fn a_release_wait_tells_of_three_failed_reads_once_and_of_a_close_without_a_merge() {
    let (config, _dir) = config("release-reports");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes = Arc::new(Releases(github.clone()));
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let store = &dispatcher.store;
    let merged = crate::store::testing::ticket(store, "one", &[]).id;
    let dropped = crate::store::testing::ticket(store, "two", &[]).id;
    store
        .append_event(merged, "merge.done", &json!({"commit": "m1"}))
        .unwrap();
    for (role, ticket) in [("scout", merged), ("surveyor", dropped)] {
        let trigger = format!("release:{ticket}");
        store.add_commitment(role, &trigger, "go on", 20).unwrap();
    }
    let told = |role: &str| -> Vec<String> {
        let filter = PostFilter {
            addressee: role,
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        };
        let posts = store.read_posts(&filter).unwrap();
        posts.iter().map(|post| post.body.clone()).collect()
    };
    let read = |fail: bool| {
        github.lock().unwrap().fail_workflow_reads(fail);
        dispatcher.fire_release_waits();
    };
    let open = || {
        let open = [CommitmentState::Open];
        store.commitments(None, &open).unwrap().len()
    };

    // A read that works starts the count again.
    for fail in [true, true, false, true, true] {
        read(fail);
    }
    assert!(told("scout").is_empty());
    for _ in 0..4 {
        read(true);
    }
    assert_eq!(told("scout").len(), 1, "{:?}", told("scout"));
    assert!(told("scout")[0].contains("3 times in a row"));
    assert_eq!(open(), 2);

    store.close_ticket(dropped).unwrap();
    read(false);
    read(false);
    assert_eq!(told("surveyor").len(), 1);
    assert!(told("surveyor")[0].contains("closed without a merge"));
    assert_eq!(open(), 1);
}

impl Lanes for RateLimited {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn releases(&self, _: &str) -> Result<Vec<Release>, ConductorError> {
        Err(ConductorError::Port(PortError::RateLimited {
            port: "github",
            wait: std::time::Duration::from_secs(60),
            message: "rate limited".to_string(),
            held_by: HeldBy::Port,
        }))
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn a_release_wait_tells_of_three_rate_limited_reads() {
    let (config, _dir) = config("release-limited");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let lanes = Arc::new(RateLimited);
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let store = &dispatcher.store;
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    store
        .append_event(ticket, "merge.done", &json!({"commit": "m1"}))
        .unwrap();
    let trigger = format!("release:{ticket}");
    store
        .add_commitment("scout", &trigger, "go on", 20)
        .unwrap();
    for _ in 0..3 {
        dispatcher.fire_release_waits();
    }
    let filter = PostFilter {
        addressee: "scout",
        after: 0,
        kind: Some(PostKind::Due),
        open_questions: false,
    };
    let posts = store.read_posts(&filter).unwrap();
    assert_eq!(posts.len(), 1);
    assert!(posts[0].body.contains("3 times in a row"));
}
