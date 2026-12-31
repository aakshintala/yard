use std::os::unix::fs::PermissionsExt;

use serde_json::json;

use super::testing::{FakeHelper, Host};
use super::*;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";

fn answer(id: &str, outcome: &str, reason: &str) -> Answer {
    Answer {
        id: Some(id.to_string()),
        action: None,
        commit: None,
        outcome: outcome.to_string(),
        reason: Some(reason.to_string()),
        running: None,
        from: None,
        to: None,
    }
}

fn back(token: Option<&str>) -> UpdateOrder {
    UpdateOrder {
        id: "deploy-3-2".to_string(),
        action: OrderKind::Previous,
        commit: OLD.to_string(),
        token: token.map(|token| LaneToken(token.to_string())),
        review_left_out: false,
    }
}

#[test]
fn a_request_has_the_fields_its_action_takes_and_only_its_owner_reads_it() {
    let dir = crate::testing::TempDir::new("update-helper", "request");
    std::fs::create_dir_all(dir.join("request")).unwrap();
    let helper = Helper {
        dir: dir.to_path_buf(),
        ..Helper::default()
    };
    let commit = NEW.to_string();
    let token = LaneToken("ghs_x".to_string());
    for (action, wanted) in [
        (
            Action::Fetch {
                commit: commit.clone(),
                token,
            },
            json!({"id": "deploy-1-1", "action": "fetch", "commit": NEW, "token": "ghs_x"}),
        ),
        (
            Action::FetchRelease {
                commit: commit.clone(),
            },
            json!({"id": "deploy-1-1", "action": "fetch_release", "commit": NEW}),
        ),
        (
            Action::Install {
                commit: commit.clone(),
                review_left_out: false,
            },
            json!({"id": "deploy-1-1", "action": "install", "commit": NEW}),
        ),
        (
            Action::Previous {
                commit,
                review_left_out: false,
            },
            json!({"id": "deploy-1-1", "action": "previous", "commit": NEW}),
        ),
        (Action::Keep, json!({"id": "deploy-1-1", "action": "keep"})),
        (Action::Undo, json!({"id": "deploy-1-1", "action": "undo"})),
    ] {
        helper.request("deploy-1-1", &action).unwrap();
        let file = helper.request_file();
        let text = std::fs::read_to_string(&file).unwrap();
        let written: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(written, wanted);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!format!("{action:?}").contains("ghs_x"));
    }
    let left = std::fs::read_dir(dir.join("request")).unwrap().count();
    assert_eq!(left, 1, "no staged file stays");
}

#[test]
fn a_request_nobody_takes_is_withdrawn_at_the_limit() {
    let dir = crate::testing::TempDir::new("update-helper", "withdrawn");
    let mut helper = Helper {
        dir: dir.to_path_buf(),
        every: Duration::from_millis(1),
        limit: Duration::ZERO,
    };
    let error = helper.ask("deploy-1-1", &Action::Keep).unwrap_err();
    assert!(error.contains("could not be written"), "{error}");
    std::fs::create_dir_all(dir.join("request")).unwrap();
    let error = helper.ask("deploy-1-1", &Action::Keep).unwrap_err();
    assert!(error.contains("did not finish deploy-1-1"), "{error}");
    assert!(!helper.request_file().exists());

    // A request the helper cannot read is answered by no id.
    helper.limit = crate::testing::wait::bound();
    let at = dir.to_path_buf();
    let refusing = std::thread::spawn(move || {
        let refused = json!({"id": null, "action": null, "commit": null, "outcome": "refused",
            "reason": "bad config", "running": null, "from": null, "to": null});
        let deadline = crate::testing::wait::Deadline::new("the request");
        while !at.join("request/request.json").exists() {
            deadline.left();
            std::thread::sleep(Duration::from_millis(1));
        }
        std::fs::write(at.join("part"), refused.to_string()).unwrap();
        std::fs::rename(at.join("part"), at.join("result.json")).unwrap();
    });
    let error = helper.ask("deploy-1-2", &Action::Keep).unwrap_err();
    assert!(error.contains("bad config"), "{error}");
    refusing.join().unwrap();
}

#[test]
fn an_answered_request_is_not_made_again() {
    let dir = crate::testing::TempDir::new("update-helper", "once");
    let fake = FakeHelper::start(&dir, Host::on(OLD, None), |_| {});
    let install = Action::Install {
        commit: NEW.to_string(),
        review_left_out: false,
    };
    let first = fake.helper.ask("deploy-1-1", &install).unwrap();
    assert_eq!(first.outcome, "refused");
    assert_eq!(fake.helper.ask("deploy-1-1", &install).unwrap(), first);
    assert_eq!(fake.taken().len(), 1);
}

#[test]
fn a_release_previous_fallback_needs_no_token() {
    let order = UpdateOrder {
        action: OrderKind::PreviousRelease,
        ..back(None)
    };
    assert_eq!(
        order
            .next(Some(&answer("deploy-3-2", "refused", NOT_THE_PREVIOUS)))
            .unwrap(),
        Some((
            "deploy-3-2-fetch".to_string(),
            Action::FetchRelease {
                commit: OLD.to_string()
            }
        ))
    );
    assert!(matches!(
        order
            .next(Some(&answer("deploy-3-2-fetch", "fetched", "")))
            .unwrap(),
        Some((_, Action::Install { .. }))
    ));
}

#[test]
fn only_a_previous_that_names_the_wrong_build_falls_back() {
    let order = UpdateOrder {
        review_left_out: true,
        ..back(Some("ghs_x"))
    };
    assert!(matches!(
        order
            .next(Some(&answer("deploy-3-2-fetch", "fetched", "")))
            .unwrap(),
        Some((
            _,
            Action::Install {
                review_left_out: true,
                ..
            }
        ))
    ));
    let order = back(Some("ghs_x"));
    let next = |last: Answer| {
        order
            .next(Some(&last))
            .unwrap()
            .map(|(id, action)| (id, matches!(action, Action::Fetch { .. })))
    };
    let fetch = Some(("deploy-3-2-fetch".to_string(), true));
    let install = Some(("deploy-3-2-install".to_string(), false));
    // Another request's answer, or none, starts the order.
    let first = Some(("deploy-3-2".to_string(), false));
    assert_eq!(next(answer("deploy-3-1", "installed", "")), first);
    assert!(matches!(
        order.next(None).unwrap(),
        Some((_, Action::Previous { .. }))
    ));
    assert_eq!(
        next(answer("deploy-3-2", "refused", NOT_THE_PREVIOUS)),
        fetch
    );
    assert_eq!(next(answer("deploy-3-2", "refused", "bad config")), None);
    assert_eq!(next(answer("deploy-3-2", "installed", "")), None);
    assert_eq!(next(answer("deploy-3-2", "restored", "")), None);
    assert_eq!(next(answer("deploy-3-2-fetch", "fetched", "")), install);
    let staged = answer("deploy-3-2-fetch", "refused", ALREADY_STAGED);
    assert_eq!(next(staged), install);
    assert_eq!(next(answer("deploy-3-2-fetch", "refused", "red")), None);
    assert_eq!(next(answer("deploy-3-2-install", "working", "")), install);
    assert_eq!(next(answer("deploy-3-2-install", "refused", "x")), None);

    let wrong = answer("deploy-3-2", "refused", NOT_THE_PREVIOUS);
    assert!(back(None).next(Some(&wrong)).is_err(), "no token to fetch");
    let install = UpdateOrder {
        action: OrderKind::Install,
        ..back(Some("ghs_x"))
    };
    assert_eq!(install.next(Some(&wrong)).unwrap(), None);
    assert!(order.is_of(&staged_of("deploy-3-2-install")));
    assert!(!order.is_of(&staged_of("deploy-3-21")));
}

fn staged_of(id: &str) -> Answer {
    answer(id, "refused", "")
}

#[test]
fn the_build_before_is_the_one_the_helpers_state_names() {
    let dir = crate::testing::TempDir::new("update-helper", "before");
    let helper = Helper {
        dir: dir.to_path_buf(),
        ..Helper::default()
    };
    assert!(helper.build_before().is_err(), "no state yet");
    let state = |state: serde_json::Value| {
        std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
        helper.build_before().unwrap()
    };
    let none = json!({"installed": NEW, "previous": null, "slot": null, "operation": null});
    assert_eq!(state(none), None);
    let kept = json!({"installed": NEW, "previous": OLD, "slot": 1, "operation": null});
    let before = BuildBefore {
        commit: OLD.to_string(),
        cli: dir.join("saved-1/yard"),
    };
    assert_eq!(state(kept), Some(before));
}

/// A Mac helper that is exiting misses the notice of a request written then,
/// and takes it only once it is written again.
#[test]
fn a_request_nobody_takes_is_written_again() {
    use std::os::unix::fs::MetadataExt;

    let dir = crate::testing::TempDir::new("update-helper", "missed");
    std::fs::create_dir_all(dir.join("request")).unwrap();
    let helper = Helper {
        dir: dir.to_path_buf(),
        every: Duration::from_millis(5),
        limit: Duration::from_secs(3),
    };
    let (request, result) = (helper.request_file(), helper.result_file());
    let taken = std::thread::spawn(move || {
        let started = Instant::now();
        let mut missed = None;
        while started.elapsed() < Duration::from_secs(3) {
            if let Ok(file) = std::fs::metadata(&request)
                && *missed.get_or_insert(file.ino()) != file.ino()
            {
                let done = json!({
                    "id": "deploy-3-2-fetch", "action": "fetch", "commit": NEW,
                    "outcome": "fetched", "reason": null, "running": OLD,
                    "from": null, "to": null,
                });
                std::fs::write(&result, done.to_string()).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let action = Action::Fetch {
        commit: NEW.to_string(),
        token: LaneToken("ghs_x".to_string()),
    };
    let answer = helper.ask("deploy-3-2-fetch", &action);
    taken.join().unwrap();
    assert_eq!(answer.unwrap().outcome, "fetched");
}
