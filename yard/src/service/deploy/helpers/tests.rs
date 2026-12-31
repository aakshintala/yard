use super::*;
use crate::service::deploy::Watch;
use crate::store::testing::store;
use crate::store::{PostFilter, PostKind};
use crate::testing::{TempDir, wait};
use crate::update_helper::testing::{FakeHelper, Host};
use std::time::Duration;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";
const THIRD: &str = "3333333333333333333333333333333333333333";

fn helpers(fake: &FakeHelper, build: &str) -> Helpers {
    let helpers = Helpers::default();
    helpers.set(fake.helper.clone(), &build[..12], "ghs_x");
    helpers
}

/// Wait for the end of the request `id`.
fn ended(helpers: &Helpers, id: &str) -> Answer {
    let mut last = None;
    wait::wait_until("the helper to answer", || {
        last = helpers.own_answer().ok();
        last.as_ref()
            .is_some_and(|last| last.id.as_deref() == Some(id) && last.outcome != "working")
    });
    last.unwrap()
}

fn told(store: &Store, addressee: &str) -> Vec<String> {
    let filter = PostFilter {
        addressee,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    let posts = store.read_posts(&filter).unwrap();
    posts
        .into_iter()
        .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
        .collect()
}

#[test]
fn yardds_own_host_fetches_installs_and_puts_back_under_the_deploys_ids() {
    let (store, _) = store();
    let dir = TempDir::new("deploy-helpers", "own");
    let fake = FakeHelper::start(&dir, Host::on(OLD, None), |_| {});
    let helpers = helpers(&fake, OLD);
    let deploy = store.begin_deploy(NEW, &[]).unwrap().unwrap();
    let token = LaneToken("ghs_x".to_string());
    let commit = NEW.to_string();
    let actions = [
        (
            Action::Fetch {
                commit: commit.clone(),
                token,
            },
            "fetched",
            OLD,
        ),
        (
            Action::Install {
                commit,
                review_left_out: false,
            },
            "installed",
            NEW,
        ),
        (
            Action::Previous {
                commit: OLD.to_string(),
                review_left_out: false,
            },
            "installed",
            OLD,
        ),
    ];
    for (n, (action, outcome, running)) in actions.iter().enumerate() {
        let id = store.deploy_request(deploy.id).unwrap().unwrap();
        helpers.request_own(&id, action).unwrap();
        assert_eq!(id, format!("{}-{}", deploy.name(), n + 1));
        // The store names the request the answer must be to.
        assert_eq!(store.deploy().unwrap().unwrap().request_id(), id);
        let answer = ended(&helpers, &id);
        assert_eq!(answer.outcome, *outcome);
        assert_eq!(answer.running.as_deref(), Some(*running));
    }
    store.end_deploy(deploy.id, "rolled back").unwrap();
    let asked = store.deploy_request(deploy.id).unwrap();
    assert_eq!(asked, None, "an ended deploy asks for nothing");
    assert_eq!(fake.taken().len(), 3);
}

/// D-1428-1: an install here would keep a store the old build may refuse.
#[test]
fn a_previous_refused_on_yardds_own_host_ends_the_deploy_and_installs_nothing() {
    let (store, _) = store();
    let dir = TempDir::new("deploy-helpers", "own-refused");
    let mut builds = Host::on(NEW, Some(THIRD));
    // Not even with the build at hand.
    builds.fetched.insert(OLD.to_string());
    let fake = FakeHelper::start(&dir, builds, |_| {});
    let helpers = helpers(&fake, NEW);
    let deploy = store.begin_deploy(OLD, &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
    let commit = OLD.to_string();
    let id = store.deploy_request(deploy.id).unwrap().unwrap();
    helpers
        .request_own(
            &id,
            &Action::Previous {
                commit,
                review_left_out: false,
            },
        )
        .unwrap();
    let answer = ended(&helpers, &id);
    assert_eq!(answer.outcome, "refused");

    let mut watch = Watch::new(fake.helper.result_file()).of_build(&NEW[..12]);
    let workers = Workers::default();
    let now = Duration::from_secs(1000);
    let held = watch.check(&store, &workers, Some("chief"), now).unwrap();
    assert_eq!(held, None);
    assert!(store.deploy_ended("failed").unwrap().is_some());
    let told = told(&store, "chief");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(answer.why()), "{}", told[0]);
    assert_eq!(fake.taken(), [("previous".to_string(), id)]);
    assert_eq!(fake.host.lock().unwrap().installed, NEW);
}

#[test]
fn left_out_host_gets_token_free_release_fallback_after_a_deploy() {
    let (store, _) = store();
    let dir = TempDir::new("deploy-helpers", "release-left-out");
    let fake = FakeHelper::start(&dir, Host::on(NEW, Some(OLD)), |_| {});
    let helpers = helpers(&fake, NEW);
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    config.service.own_repo = None;
    config.repos.clear();
    let deploy = store
        .begin_deploy_without(NEW, &["lane-b".into()], &["lane-b".into()], None)
        .unwrap()
        .unwrap();
    store.end_deploy(deploy.id, "done").unwrap();
    let (order, reason) = helpers.refusing(&config, &store, &TokenCache::default(), "lane-b", None);
    assert!(reason.is_none());
    let order = order.unwrap();
    assert_eq!(order.action, OrderKind::PreviousRelease);
    assert!(order.token.is_none());
    let refused = Answer {
        id: Some(order.id.clone()),
        action: Some("previous".into()),
        outcome: "refused".into(),
        reason: Some(crate::update_helper::NOT_THE_PREVIOUS.into()),
        running: None,
        from: None,
        to: None,
        commit: None,
    };
    assert!(matches!(
        order.next(Some(&refused)).unwrap(),
        Some((_, Action::FetchRelease { .. }))
    ));
}

#[test]
fn a_refused_worker_is_named_a_build_only_once_yardd_is_on_the_deploys() {
    let (store, _) = store();
    let dir = TempDir::new("deploy-helpers", "named");
    let mut builds = Host::on(OLD, None);
    builds.fetched.insert(NEW.to_string());
    let fake = FakeHelper::start(&dir, builds, |_| {});
    let helpers = helpers(&fake, NEW);
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let tokens = TokenCache::default();
    let refusing =
        |last: Option<&Answer>| helpers.refusing(&config, &store, &tokens, "lane-b", last);

    assert_eq!(refusing(None), (None, None), "no deploy");
    let deploy = store.begin_deploy(NEW, &[]).unwrap().unwrap();
    assert_eq!(refusing(None), (None, None), "yardd has yet to install");
    store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
    assert_eq!(refusing(None), (None, None), "its helper did nothing yet");
    let commit = NEW.to_string();
    let id = store.deploy_request(deploy.id).unwrap().unwrap();
    helpers
        .request_own(
            &id,
            &Action::Install {
                commit,
                review_left_out: false,
            },
        )
        .unwrap();
    let mut last = ended(&helpers, &id);
    let order = UpdateOrder {
        id,
        action: OrderKind::Install,
        commit: NEW.to_string(),
        token: None,
        review_left_out: false,
    };
    // yardd as it starts again, over the same store.
    let restarted = |last: &Answer| {
        let helpers = self::helpers(&fake, NEW);
        helpers.refusing(&config, &store, &tokens, "lane-b", Some(last))
    };
    let named = (Some(order.clone()), None);
    assert_eq!(refusing(None), named);
    let own = helpers.refusing(&config, &store, &tokens, &config.service.host, None);
    assert_eq!(own, (None, None), "yardd's own host has its own helper");
    let earlier = Answer {
        id: Some("deploy-999-1".to_string()),
        ..last.clone()
    };
    assert_eq!(refusing(Some(&earlier)), named);
    assert_eq!(told(&store, OWNER), Vec::<String>::new());

    // A helper that never answered is told of once, and asked again.
    let unanswered = Answer {
        outcome: UNANSWERED.to_string(),
        reason: Some("no helper runs".to_string()),
        ..last.clone()
    };
    for _ in 0..2 {
        let (again, says) = refusing(Some(&unanswered));
        assert_eq!(again.as_ref(), Some(&order));
        assert!(says.unwrap().contains("no helper runs"));
    }
    assert_eq!(restarted(&unanswered).0, Some(order));
    assert_eq!(told(&store, OWNER).len(), 1);

    // One that ended it, with the worker still of another build, is not.
    for (outcome, reason) in [
        ("installed", "still runs another"),
        ("refused", "bad config"),
    ] {
        last.outcome = outcome.to_string();
        last.reason = Some("bad config".to_string());
        let (again, says) = refusing(Some(&last));
        assert_eq!(again, None, "{outcome}");
        assert!(says.unwrap().contains(reason), "{outcome}");
        assert!(restarted(&last).1.unwrap().contains(reason), "{outcome}");
    }
    assert_eq!(told(&store, OWNER).len(), 3);
}
