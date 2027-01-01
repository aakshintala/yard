//! Low installation-core allowance notices. These never hold tickets or send requests.
use crate::config::RoleList;
use crate::store::{Store, StoreError};
use crate::types::Timestamp;

pub(super) fn alert(store: &Store, roles: &RoleList) -> Result<(), StoreError> {
    let counts = store.github_route_counts()?;
    for allowance in store.github_allowances()? {
        if allowance.limit <= 0
            || i128::from(allowance.remaining) * 5 >= i128::from(allowance.limit)
        {
            continue;
        }
        let at = Timestamp(allowance.window * 1000);
        let key = format!(
            "GitHub {} allowance for {} window {} {}",
            allowance.app,
            allowance.account,
            crate::store::cards::local_date(at),
            crate::store::cards::clock_words(at, at)
        );
        let reset = Timestamp(allowance.reset * 1000);
        let routes = counts
            .iter()
            .filter(|r| {
                r.app == allowance.app && r.account.as_deref() == Some(allowance.account.as_str())
            })
            .take(3)
            .map(|r| format!("{}: {}", r.name(), r.count))
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!(
            "{key}: low allowance\n\n{} for {} has {} of {} core requests remaining; resets {} {} in your time zone.\n\nLargest routes in the last hour (retries included):\n{routes}\n\nNo tickets are held by this warning.",
            allowance.app,
            allowance.account,
            allowance.remaining,
            allowance.limit,
            crate::store::cards::local_date(reset),
            crate::store::cards::clock_words(reset, reset)
        );
        for role in roles.names() {
            store.alert_once(role, None, &key, &body)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::store::{GithubCall, PostFilter, PostKind};
    use std::{sync::Arc, time::Duration};

    fn answer(app: &str, reset: i64, remaining: i64) -> GithubCall {
        GithubCall {
            app: app.into(),
            method: "GET".into(),
            route: "/a".into(),
            status: Some(200),
            remaining: Some(remaining),
            rate_limit: Some(5000),
            rate_reset: Some(reset),
            rate_resource: Some("core".into()),
            installation_token: Some(true),
            ticket: None,
            actor: None,
            outcome: None,
            caller: None,
        }
    }
    /// Record `call` for the account `one`.
    fn record(store: &Store, call: &GithubCall) {
        store
            .record_github_call_for_account(call, Some("one"))
            .unwrap();
    }
    fn posts(store: &Store) -> Vec<String> {
        store
            .read_posts(&PostFilter {
                addressee: "surveyor",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .map(|p| format!("{}\n{}", p.body, p.detail.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn threshold_windows_apps_and_restart_are_independent() {
        let dir = crate::testing::temp_path("github-allowance-restart");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        let roles = RoleList::of(&["surveyor"]);
        record(&store, &answer("agents", 3599, 1000));
        alert(&store, &roles).unwrap();
        assert!(posts(&store).is_empty(), "exactly a fifth");
        record(&store, &answer("agents", 3601, 999));
        alert(&store, &roles).unwrap();
        assert_eq!(posts(&store).len(), 1);
        assert!(posts(&store)[0].contains("999 of 5000"));
        assert!(posts(&store)[0].contains("GET /a: 2"));
        // Close reset values straddling an hourly rounding boundary.
        record(&store, &answer("agents", 3598, 998));
        alert(&store, &roles).unwrap();
        assert_eq!(posts(&store).len(), 1);
        drop(store);
        let store = Store::open(&path, clock.clone()).unwrap();
        alert(&store, &roles).unwrap();
        assert_eq!(posts(&store).len(), 1, "persistent across restart");
        record(&store, &answer("reviewer", 3601, 1));
        alert(&store, &roles).unwrap();
        assert_eq!(posts(&store).len(), 2);
        clock.advance(Duration::from_secs(3601));
        record(&store, &answer("agents", clock.now().0 / 1000 + 3600, 1));
        alert(&store, &roles).unwrap();
        assert_eq!(posts(&store).len(), 3);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nearby_resets_across_ten_minute_boundary_share_earliest_row() {
        let (store, _) = crate::store::testing::store();
        let roles = RoleList::of(&["surveyor"]);
        for reset in [4199, 4201, 4197] {
            record(&store, &answer("agents", reset, 1));
            alert(&store, &roles).unwrap();
        }
        assert_eq!(posts(&store).len(), 1);
        assert_eq!(store.github_allowances().unwrap()[0].window, 4199);
    }

    #[test]
    fn other_resources_app_auth_and_legacy_rows_do_not_alert() {
        let (store, _) = crate::store::testing::store();
        let roles = RoleList::of(&["surveyor"]);
        let mut row = answer("agents", 3600, 1);
        row.rate_resource = Some("graphql".into());
        record(&store, &row);
        row.rate_resource = Some("core".into());
        row.installation_token = Some(false);
        record(&store, &row);
        row.installation_token = None;
        row.rate_limit = None;
        row.rate_reset = None;
        row.rate_resource = None;
        record(&store, &row);
        alert(&store, &roles).unwrap();
        assert!(posts(&store).is_empty());
        assert!(store.github_allowances().unwrap().is_empty());
    }

    /// Rows for two accounts of one App, in one reset window.
    fn two_accounts(store: &Store, low: i64, other: i64) {
        for (account, route, remaining) in [("low-org", "/low", low), ("other", "/other", other)] {
            let mut row = answer("agents", 3600, remaining);
            row.route = route.into();
            store
                .record_github_call_for_account(&row, Some(account))
                .unwrap();
        }
    }

    #[test]
    fn a_low_account_is_warned_of_though_a_full_ones_row_is_newest() {
        let (store, _) = crate::store::testing::store();
        two_accounts(&store, 10, 4990);
        alert(&store, &RoleList::of(&["surveyor"])).unwrap();
        let posts = posts(&store);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].contains("agents for low-org has 10 of 5000"));
        assert!(posts[0].contains("GET /low: 1"));
        assert!(!posts[0].contains("other"), "{}", posts[0]);
    }

    #[test]
    fn two_low_accounts_are_each_warned_of_once_across_a_restart() {
        let dir = crate::testing::TempDir::new("github-allowance", "accounts-restart");
        let path = dir.path().join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1000)));
        let roles = RoleList::of(&["surveyor"]);
        for _ in 0..2 {
            let store = Store::open(&path, clock.clone()).unwrap();
            two_accounts(&store, 10, 20);
            alert(&store, &roles).unwrap();
            let posts = posts(&store);
            assert_eq!(posts.len(), 2, "{posts:?}");
            for words in ["for low-org has 10 of", "for other has 20 of"] {
                assert!(posts.iter().any(|p| p.contains(words)), "{posts:?}");
            }
        }
    }

    #[test]
    fn rows_with_no_account_raise_nothing() {
        let (store, _) = crate::store::testing::store();
        store
            .record_github_call(&answer("agents", 3600, 1))
            .unwrap();
        alert(&store, &RoleList::of(&["surveyor"])).unwrap();
        assert!(posts(&store).is_empty());
    }
}
