//! The alert of a failed check outside `main_checks`, routed by config
//! (t-650): `[alerts] check_outside_main` names the roles it goes to.

use std::time::Duration;

use super::*;

/// `[alerts] check_outside_main` names the roles the alert goes to: with
/// roles named otherwise, each gets it once a day and flywheel none.
#[test]
fn a_failed_check_outside_main_checks_goes_to_the_roles_alerts_names() {
    let dir = TempDir::new("disp", "main-outside-routed");
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n\n[alerts]\n\
         check_outside_main = [\"ops\", \"design\"]\n",
        crate::config::testing::full("yard.db")
    );
    let mut config = crate::config::testing::parse(&text, dir.path()).unwrap();
    for repo in config.repos.values_mut() {
        repo.required_checks.clear();
        repo.main_checks = vec!["test".to_string()];
    }
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let lanes = Arc::new(MainFailing::red(vec!["nightly"]));
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), lanes, shared.clone()).unwrap();
    for wait in [0, 60, 24 * 60 * 60] {
        fake.advance(Duration::from_secs(wait));
        dispatcher.tick().unwrap();
        assert!(!shared.lock().red.contains(&repo));
    }
    let store = Store::open(&config.database, clock).unwrap();
    let alerts_to = |role: &str| -> Vec<String> {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: role,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.addressee == role)
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    };
    for role in ["ops", "design"] {
        let alerts = alerts_to(role);
        assert_eq!(alerts.len(), 2, "{role}, one a day: {alerts:?}");
        assert!(alerts[0].contains("`nightly`"), "{role}: {alerts:?}");
    }
    assert_eq!(alerts_to("flywheel"), Vec::<String>::new());
}

/// t-1597: with `check_outside_main` unset, each repo's failed check outside
/// main goes to that repo's role and not to the other's.
#[test]
fn an_unset_check_outside_main_goes_to_each_repos_role() {
    let dir = TempDir::new("disp", "main-outside-repo-role");
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n",
        crate::config::testing::full("yard.db")
    );
    let mut config = crate::config::testing::parse(&text, dir.path()).unwrap();
    let mut widgets = config.repos["example/widgets"].clone();
    widgets.required_checks.clear();
    widgets.main_checks = vec!["test".to_string()];
    widgets.role = Some("ops".to_string());
    let mut gadgets = widgets.clone();
    gadgets.role = Some("design".to_string());
    config.repos.insert("example/widgets".to_string(), widgets);
    config.repos.insert("example/gadgets".to_string(), gadgets);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let lanes = Arc::new(MainFailing::red(vec!["nightly"]));
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config.clone(), clock.clone(), lanes, shared).unwrap();
    dispatcher.tick().unwrap();
    let store = Store::open(&config.database, clock).unwrap();
    for (role, repo, other) in [
        ("ops", "example/widgets", "example/gadgets"),
        ("design", "example/gadgets", "example/widgets"),
    ] {
        let alerts: Vec<String> = store
            .read_posts(&crate::store::PostFilter {
                addressee: role,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.addressee == role)
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect();
        assert_eq!(alerts.len(), 1, "{role}: {alerts:?}");
        assert!(alerts[0].contains(repo), "{role}: {alerts:?}");
        assert!(!alerts[0].contains(other), "{role}: {alerts:?}");
    }
}
