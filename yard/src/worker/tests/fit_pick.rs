//! models.md M6: whether a host fits a ticket is read on the candidate host's
//! own refusals, whatever review trust routes the review to.

use super::*;
use crate::service::tokens::LaneTokens;
use crate::service::{Lanes, LiveLanes};

/// With review trust on and the review worker refusing nothing, a lane host
/// that refuses the review harness is still a gap for the review step, and
/// the pick a routed review makes is the review worker's.
#[test]
fn a_gap_is_read_on_the_lane_hosts_refusals_whatever_review_trust_routes() {
    let lane = Lane::new("fit-pick-routed", "true");
    let review = &lane.config.models.review.get(Tier::Normal)[0];
    let harness = review
        .harness
        .clone()
        .unwrap_or_else(|| lane.config.harness.keys().next().unwrap().clone());
    lane.shared
        .workers
        .get("lane-host")
        .unwrap()
        .receive(Message::Capacity {
            lanes: None,
            builds: None,
            jobs: None,
            repos: Vec::new(),
            only_marked: false,
            refuse_harness: vec![harness.clone()],
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
    lane.store.trust_reviews("owner").unwrap();
    let lanes = LiveLanes {
        config: crate::config::Live::from(lane.config.clone()),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };

    let gap = lanes.harness_gap(
        &lane.store,
        lane.ticket,
        "lane-host",
        JobKind::Review,
        Tier::Normal,
    );
    assert_eq!(gap, Some(true), "the lane host refuses {harness}");
    let routed = lanes
        .pick(
            &lane.store,
            lane.ticket,
            "lane-host",
            JobKind::Review,
            Tier::Normal,
            &Default::default(),
        )
        .unwrap();
    assert!(!routed.harness_gap, "the review worker refuses nothing");
    let fit = lanes
        .fit_pick(
            &lane.store,
            lane.ticket,
            "lane-host",
            JobKind::Review,
            Tier::Normal,
            &Default::default(),
        )
        .unwrap();
    assert!(fit.harness_gap && fit.chosen.is_none(), "{fit:?}");
}

/// An admission pick reads the lists in force, stored values over the file:
/// a `yard set` made after yardd started changes what the next pick chooses.
#[test]
fn an_admission_pick_reads_the_stored_lists() {
    let lane = Lane::new("fit-pick-stored", "true");
    let lanes = LiveLanes {
        config: lane.config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let chosen = |lanes: &LiveLanes| {
        lanes
            .fit_pick(
                &lane.store,
                lane.ticket,
                "lane-host",
                JobKind::Build,
                Tier::Normal,
                &Default::default(),
            )
            .unwrap()
            .chosen
            .unwrap()
            .model
    };
    assert_eq!(chosen(&lanes), "model-a");
    crate::settings::set(
        &lane.config,
        &lane.store,
        "models.build.normal",
        Some("[\"model-a-large\"]"),
        "flywheel",
        "claude weekly at 9%",
    )
    .unwrap();
    assert_eq!(chosen(&lanes), "model-a-large");
    let with_set = crate::settings::in_force(&lane.config, &lane.store).unwrap();

    crate::settings::set(
        &lane.config,
        &lane.store,
        "models.build.normal",
        None,
        "flywheel",
        "quota is back",
    )
    .unwrap();
    assert_eq!(chosen(&lanes), "model-a");

    // A reload whose file has another list for the step.
    let mut reloaded = lane.config.clone();
    reloaded.models.build = with_set.models.build.clone();
    lanes.config.replace(reloaded, Default::default());
    assert_eq!(chosen(&lanes), "model-a-large");
}
