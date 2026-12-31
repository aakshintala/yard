//! `[alerts]`: the roles alerts go to, and the minutes for the owner and
//! for a role's presence (console-api.md, Alerts a role acts on).

use std::path::Path;

use super::{RoleList, testing};

#[test]
fn alerts_name_configured_roles_and_wait_at_least_a_minute_for_the_owner() {
    let text = testing::full("yard.db");
    let alerts = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .park_routing()
        .alerts;
    // No chief: the role `[tickets] unknown_filer` names (D-1708-1).
    assert_eq!(alerts.host, "surveyor");
    assert_eq!(alerts.github_repo, "surveyor");
    assert_eq!(alerts.ci_queued, "surveyor");
    assert_eq!(alerts.token_cap, "surveyor");
    assert_eq!(alerts.activation_failed, "surveyor");
    assert_eq!(alerts.owner_after_minutes, 60);
    assert_eq!(alerts.present_minutes, 20);
    let set = format!(
        "{text}\n[roles.machines]\n\n[alerts]\nhost = \"machines\"\ntoken_cap = \"surveyor\"\n\
         owner_after_minutes = 5\n"
    );
    let alerts = crate::config::testing::parse(&set, Path::new(""))
        .unwrap()
        .alerts;
    assert_eq!(
        (
            alerts.host.first(),
            alerts.token_cap.first(),
            alerts.owner_after_minutes
        ),
        ("machines", "surveyor", 5)
    );
    for key in [
        "host",
        "github_repo",
        "ci_queued",
        "token_cap",
        "activation_failed",
    ] {
        let bad = format!("{text}\n[alerts]\n{key} = \"nobody\"\n");
        let error = crate::config::testing::parse(&bad, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!(
                "[alerts] {key} = \"nobody\" names no configured role"
            )),
            "{error}"
        );
    }
    for key in ["owner_after_minutes", "present_minutes"] {
        let zero = format!("{text}\n[alerts]\n{key} = 0\n");
        let error = crate::config::testing::parse(&zero, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("{key} is 0")), "{error}");
    }
}

/// D-1708-1: a role named coordinator is like any other and takes no unset
/// `idle`. `stall` and `churn` stay unset for the ticket's repo's
/// role; a set key is kept (pipeline.md section 8).
#[test]
fn unset_idle_goes_to_no_role_by_its_name() {
    let text = testing::full("yard.db");
    let none = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .alerts;
    assert_eq!((none.stall, none.churn), (None, None));
    assert_eq!(none.idle, "surveyor");
    let with = format!("{text}\n[roles.coordinator]\n");
    let alerts = crate::config::testing::parse(&with, Path::new(""))
        .unwrap()
        .alerts;
    assert_eq!((alerts.stall, alerts.churn), (None, None));
    assert_eq!(alerts.idle, "surveyor");
    let set = format!(
        "{with}\n[alerts]\nstall = [\"flywheel\", \"surveyor\"]\nchurn = \"surveyor\"\n\
         idle = \"switchyard\"\n"
    );
    let alerts = crate::config::testing::parse(&set, Path::new(""))
        .unwrap()
        .alerts;
    assert_eq!(alerts.stall, Some(RoleList::of(&["flywheel", "surveyor"])));
    assert_eq!(alerts.churn, Some(RoleList::of(&["surveyor"])));
    assert_eq!(alerts.idle, "switchyard");
}

/// t-1719: `ci:<repo>` goes to that repo's role while `[alerts] ci` is unset,
/// and to the set key's role for every repo; `ci-queued` does not move.
#[test]
fn a_ci_wait_goes_to_the_repos_role_unless_ci_is_set() {
    let text = format!("{}\n[roles.ops]\n", testing::full("yard.db"));
    let of = |extra: &str, name: &str| {
        let alerts = crate::config::testing::parse(&format!("{text}{extra}"), Path::new(""))
            .unwrap()
            .alerts;
        alerts.condition(name, |_| "ops".to_string()).unwrap()
    };
    assert_eq!(of("", "ci:example/gadgets"), "ops");
    assert_eq!(of("", "ci-queued:example/gadgets"), "surveyor");
    let set = "\n[alerts]\nci = \"surveyor\"\n";
    assert_eq!(of(set, "ci:example/gadgets"), "surveyor");
    let bad = format!("{text}\n[alerts]\nci = \"nobody\"\n");
    let error = crate::config::testing::parse(&bad, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[alerts] ci = \"nobody\" names no configured role"),
        "{error}"
    );
}

/// t-1598, t-1719: `yard config check` lists who takes each repo's CI waits,
/// stalls and churn while their key is unset, and leaves out a key that is
/// set.
#[test]
fn config_check_lists_unset_ci_stall_and_churn_per_repo() {
    let text = format!("{}\n[roles.ops]\n", testing::full("yard.db"));
    let routes = |alerts: &str| {
        let mut config =
            crate::config::testing::parse(&format!("{text}{alerts}"), Path::new("")).unwrap();
        let mut other = config.repos["example/widgets"].clone();
        other.role = Some("ops".to_string());
        config.repos.insert("example/gadgets".to_string(), other);
        super::route_check::repo_alerts(&config)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        routes(""),
        [
            "example/gadgets ci alerts: ops",
            "example/gadgets stall alerts: ops",
            "example/gadgets churn alerts: ops",
            "example/widgets ci alerts: flywheel",
            "example/widgets stall alerts: flywheel",
            "example/widgets churn alerts: flywheel",
        ]
    );
    assert_eq!(
        routes("\n[alerts]\nci = \"surveyor\"\nstall = \"surveyor\"\n"),
        [
            "example/gadgets churn alerts: ops",
            "example/widgets churn alerts: flywheel",
        ]
    );
}

#[test]
fn opening_alert_follows_configured_and_unset_host_routes() {
    for (roles, alerts, expected) in [
        (
            "[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n",
            "[alerts]\nhost = [\"ops\", \"pace\"]\n",
            vec!["ops", "pace"],
        ),
        (
            "[roles.ops]\nchief = true\nactivations = false\n",
            "",
            vec!["ops"],
        ),
        ("[roles.ops]\n", "", vec!["ops"]),
    ] {
        let text = crate::config::testing::only("yard.db", "ops") + "\n" + roles + "\n" + alerts;
        let config = crate::config::testing::parse(&text, std::path::Path::new("")).unwrap();
        let store = crate::store::Store::in_memory(std::sync::Arc::new(
            crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1)),
        ))
        .unwrap()
        .with_routing(config.park_routing());
        assert!(
            store
                .serves_none_open("box", "Serves none of repo (no clone)")
                .unwrap()
        );
        assert!(
            !store
                .serves_none_open("box", "Serves none of repo (no clone)")
                .unwrap()
        );
        let posts = store.posts_since(crate::types::Timestamp(0)).unwrap();
        let recipients: Vec<&str> = posts
            .iter()
            .filter(|p| p.kind == crate::store::PostKind::Alert)
            .map(|p| p.addressee.as_str())
            .collect();
        assert_eq!(recipients, expected);
    }
}

/// F-3468: a key's list reaches every role it names. A stop's alert goes
/// to each role `[alerts] host` lists, once.
#[test]
fn a_stop_alerts_every_role_the_host_key_lists() {
    let (mut store, _) = crate::store::testing::store();
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n\n[alerts]\nhost = [\"ops\", \"pace\"]\n",
        crate::config::testing::full("yard.db")
    );
    let routing = crate::config::testing::parse(&text, std::path::Path::new(""))
        .unwrap()
        .park_routing();
    store.set_routing(routing).unwrap();
    for n in 1..=2 {
        store
            .dispatch_failed("box", "fix", "m", crate::types::JobId(n), "error a", 2)
            .unwrap();
    }
    let sent = |to: &str| -> Vec<String> {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: to,
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| {
                post.addressee == to
                    && post.sender == "yardd"
                    && post.kind == crate::store::PostKind::Alert
            })
            .map(|post| post.body)
            .collect()
    };
    let [first] = sent("ops").try_into().unwrap();
    let [copy] = sent("pace").try_into().unwrap();
    assert!(
        first.starts_with("Dispatch stopped: fix:m on box"),
        "{first}"
    );
    assert_eq!(first, copy);
    assert!(
        sent("switchyard").is_empty(),
        "the default role is not named"
    );
}
