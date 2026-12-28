//! Open ticket pull requests at a repo's lane count hold new starts
//! (order.md section 3, Open pull requests limit new starts).

use std::net::{TcpListener, TcpStream};

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::store::Reason;
use crate::worker::protocol::Message;

const REPO: &str = "example/widgets";

struct Rig {
    config: Config,
    clock: Arc<dyn Clock>,
    store: Store,
    shared: Shared,
    _dir: TempDir,
}

/// The service host with 3 lanes, its readings in, and no ticket.
fn rig(name: &str, edit: impl FnOnce(&mut Config)) -> Rig {
    let (config, dir) = config(name);
    let mut config = one_build_entry(config, 3);
    edit(&mut config);
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Shared::new(1);
    shared
        .slots(&config.service.host)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    Rig {
        config,
        clock,
        store,
        shared,
        _dir: dir,
    }
}

impl Rig {
    /// An open ticket of the repo with its pull request open.
    fn with_pr(&self, title: &str, pr: u64) -> TicketId {
        let id = ticket(&self.store, title, &[]).id;
        assert_eq!(self.store.ticket(id).unwrap().repo, REPO);
        self.store
            .append_event(id, "open_pr.done", &json!({"pr": pr}))
            .unwrap();
        id
    }

    fn admit(&self, id: TicketId) -> Result<String, Refusal> {
        admission(
            &self.store,
            &self.config,
            &Failing,
            &self.shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap()
    }

    fn open_prs(&self) -> OpenPrs {
        open_prs(&self.store, &self.config, &self.shared, REPO).unwrap()
    }
}

fn held(open: usize, limit: u32) -> Refusal {
    Refusal::OpenPrs {
        repo: REPO.to_string(),
        open,
        limit,
    }
}

/// An external close is reconciled before the count, and a reopen reverses it.
#[test]
fn a_pr_closed_on_github_without_a_ticket_event_is_not_counted() {
    use crate::ports::github::{CheckState, GitHub, OpenPr, PrState, fake::FakeCodeHost};
    use crate::types::CommitSha;

    let rig = rig("open-prs-closed-externally", |_| {});
    let github = FakeCodeHost::new();
    let head = CommitSha("abc".to_string());
    let pr = github
        .open_pr(&OpenPr {
            repo: REPO.to_string(),
            branch: "yard/t-1".to_string(),
            head: head.clone(),
            title: "a".to_string(),
            body: String::new(),
            draft: false,
            labels: vec![],
        })
        .unwrap();
    let id = rig.with_pr("a", pr.0 as u64);
    let mut snapshot = FakeCodeHost::snapshot(&head, CheckState::Passed);
    snapshot.state = PrState::Closed;
    github.set_pr(pr, snapshot).unwrap();
    // The refresh reads the same GitHub state that the live lane reads.
    super::super::watch::reconcile_ticket_prs(&rig.store, |repo, pr| {
        github
            .fetch_pr(repo, pr)
            .ok()
            .map(|snapshot| snapshot.state)
    })
    .unwrap();
    assert_eq!(rig.store.open_ticket_prs(REPO).unwrap(), 0);
    super::super::watch::reconcile_ticket_prs(&rig.store, |_, _| None).unwrap();
    assert_eq!(rig.store.open_ticket_prs(REPO).unwrap(), 0);
    rig.store
        .append_event(
            id,
            "parked",
            &json!({"step": "wait_ci", "reason": "pr_closed", "seen": "closed", "logs": []}),
        )
        .unwrap();
    let mut snapshot = FakeCodeHost::snapshot(&head, CheckState::Passed);
    snapshot.state = PrState::Open;
    github.set_pr(pr, snapshot).unwrap();
    super::super::watch::reconcile_ticket_prs(&rig.store, |repo, pr| {
        github
            .fetch_pr(repo, pr)
            .ok()
            .map(|snapshot| snapshot.state)
    })
    .unwrap();
    assert_eq!(rig.store.open_ticket_prs(REPO).unwrap(), 1);
}

#[test]
fn a_reopened_pr_parked_before_the_first_observation_counts() {
    use crate::ports::github::PrState;
    let rig = rig("open-prs-old-park-reopened", |_| {});
    let id = rig.with_pr("a", 1);
    rig.store
        .append_event(
            id,
            "parked",
            &json!({"step": "wait_ci", "reason": "pr_closed", "seen": "closed", "logs": []}),
        )
        .unwrap();
    assert_eq!(rig.store.open_ticket_prs(REPO).unwrap(), 0);
    super::super::watch::reconcile_ticket_prs(&rig.store, |_, _| Some(PrState::Open)).unwrap();
    assert!(
        rig.store
            .events(id)
            .unwrap()
            .iter()
            .any(|e| e.name == "pr.observed_open")
    );
    assert_eq!(rig.store.open_ticket_prs(REPO).unwrap(), 1);
}

/// With 3 lanes and 3 open ticket PRs an unstarted ticket waits with
/// `open_prs`, its detail the count and the limit. One merge lets it in.
#[test]
fn three_open_ticket_prs_on_three_lanes_hold_an_unstarted_ticket() {
    let rig = rig("open-prs-hold", |_| {});
    let first = rig.with_pr("a", 1);
    rig.with_pr("b", 2);
    rig.with_pr("c", 3);
    let new = ticket(&rig.store, "new", &[]).id;

    let refused = rig.admit(new).unwrap_err();
    assert_eq!(refused, held(3, 3));
    assert_eq!(refused.reason(), Some(Reason::OpenPrs));
    assert_eq!(Reason::OpenPrs.name(), "open_prs");
    assert_eq!(
        refused.to_string(),
        "open ticket PRs of example/widgets: 3 of 3"
    );

    rig.store
        .append_event(first, "merge.done", &json!({"commit": "c1"}))
        .unwrap();
    assert_eq!(rig.open_prs(), OpenPrs { open: 2, limit: 3 });
    assert_eq!(rig.admit(new), Ok(rig.config.service.host.clone()));
}

/// The repo cap is applied to live settings, but never exceeds lane count.
#[test]
fn a_live_repo_limit_holds_new_starts_and_can_be_lowered() {
    let rig = rig("open-prs-repo-limit", |_| {});
    rig.with_pr("a", 1);
    rig.with_pr("b", 2);
    let new = ticket(&rig.store, "new", &[]).id;
    assert_eq!(rig.open_prs(), OpenPrs { open: 2, limit: 3 });
    let key = format!("repos.{REPO}.open_pr_limit");
    crate::settings::set(
        &rig.config,
        &rig.store,
        &key,
        Some("2"),
        crate::store::ADMIN,
        "pace starts",
    )
    .unwrap();
    let mut config = crate::settings::in_force(&rig.config, &rig.store).unwrap();
    config
        .hosts
        .get_mut(&rig.config.service.host)
        .unwrap()
        .lanes = 3;
    assert_eq!(
        open_prs(&rig.store, &config, &rig.shared, REPO).unwrap(),
        OpenPrs { open: 2, limit: 2 }
    );
    assert_eq!(
        admission(
            &rig.store,
            &config,
            &Failing,
            &rig.shared,
            new,
            None,
            &mut Default::default()
        )
        .unwrap(),
        Err(held(2, 2))
    );
    config.repos.get_mut(REPO).unwrap().open_pr_limit = Some(1);
    assert_eq!(
        open_prs(&rig.store, &config, &rig.shared, REPO)
            .unwrap()
            .limit,
        1
    );
    config.repos.get_mut(REPO).unwrap().open_pr_limit = Some(5);
    assert_eq!(
        open_prs(&rig.store, &config, &rig.shared, REPO)
            .unwrap()
            .limit,
        3
    );
    assert!(
        crate::settings::set(
            &rig.config,
            &rig.store,
            &key,
            Some("0"),
            crate::store::ADMIN,
            "invalid"
        )
        .is_err()
    );
}

/// A started ticket (its build done) is not held: finishing it is what
/// lowers the count.
#[test]
fn a_started_ticket_still_runs_at_the_limit() {
    let rig = rig("open-prs-started", |config| {
        config.repos.get_mut(REPO).unwrap().open_pr_limit = Some(2);
    });
    for (title, pr) in [("a", 1), ("b", 2)] {
        rig.with_pr(title, pr);
    }
    let started = ticket(&rig.store, "started", &[]).id;
    rig.store
        .append_event(started, "build.done", &json!({"job": 1, "commit": "abc"}))
        .unwrap();
    assert_eq!(rig.admit(started), Ok(rig.config.service.host.clone()));
}

/// A `fixes_main` ticket starts at the limit while main is red, and is
/// held like any other while main is green.
#[test]
fn a_fixes_main_ticket_on_a_red_main_starts() {
    let rig = rig("open-prs-fix", |_| {});
    for (title, pr) in [("a", 1), ("b", 2), ("c", 3)] {
        rig.with_pr(title, pr);
    }
    let fix = ticket(&rig.store, "fix", &[]).id;
    rig.store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    assert_eq!(rig.admit(fix), Err(held(3, 3)));
    rig.shared.lock().red.insert(REPO.to_string());
    assert_eq!(rig.admit(fix), Ok(rig.config.service.host.clone()));
}

/// Only an open ticket's PR in yard's record counts: a pull request no
/// open ticket owns (a ticket without one, a closed ticket's, one closed
/// unmerged) is left out.
#[test]
fn a_pr_no_open_ticket_owns_does_not_count() {
    let rig = rig("open-prs-unowned", |_| {});
    rig.with_pr("a", 1);
    rig.with_pr("b", 2);
    ticket(&rig.store, "no pr", &[]);
    let closed = rig.with_pr("closed", 4);
    rig.store.close_ticket(closed).unwrap();
    let abandoned = rig.with_pr("abandoned", 5);
    rig.store
        .append_event(abandoned, "after_merge.pr_closed", &json!({"pr": 5}))
        .unwrap();
    // A docs PR opened by hand has no ticket and so no record here.
    assert_eq!(rig.open_prs(), OpenPrs { open: 2, limit: 3 });
    let new = ticket(&rig.store, "new", &[]).id;
    assert_eq!(rig.admit(new), Ok(rig.config.service.host.clone()));
}

/// A PR yard saw closed without merging (a `pr_closed` park, the ticket
/// still open) is left out until an unpark says it was reopened; a park of
/// another reason leaves the PR counted.
#[test]
fn a_pr_seen_closed_without_merging_does_not_count_until_reopened() {
    let rig = rig("open-prs-closed", |_| {});
    rig.with_pr("a", 1);
    rig.with_pr("b", 2);
    let closed = rig.with_pr("c", 3);
    let new = ticket(&rig.store, "new", &[]).id;
    assert_eq!(rig.admit(new), Err(held(3, 3)));

    let park = |reason: &str| {
        rig.store
            .append_event(
                closed,
                "parked",
                &json!({"step": "wait_ci", "reason": reason, "seen": "x", "logs": []}),
            )
            .unwrap();
    };
    park("ci_failed");
    assert_eq!(rig.open_prs(), OpenPrs { open: 3, limit: 3 });

    park("pr_closed");
    assert_eq!(rig.open_prs(), OpenPrs { open: 2, limit: 3 });
    assert_eq!(rig.admit(new), Ok(rig.config.service.host.clone()));
    // The pass this admission started ends.
    {
        let mut state = rig.shared.lock();
        state.running.remove(&new);
        state.on_host.remove(&new);
    }

    rig.store
        .append_event(closed, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    assert_eq!(rig.open_prs(), OpenPrs { open: 3, limit: 3 });
    assert_eq!(rig.admit(new), Err(held(3, 3)));

    // Closed again, then a new PR opens for the ticket.
    park("pr_closed");
    assert_eq!(rig.open_prs().open, 2);
    rig.store
        .append_event(closed, "open_pr.done", &json!({"pr": 9}))
        .unwrap();
    assert_eq!(rig.open_prs().open, 3);
}

/// A red release run does not make main red: the fix for a red main skips
/// the limit, a `fixes_main` ticket on a green main with a red release does
/// not.
#[test]
fn a_red_release_run_does_not_lift_the_limit_for_a_fixes_main_ticket() {
    let rig = rig("open-prs-release-red", |_| {});
    for (title, pr) in [("a", 1), ("b", 2), ("c", 3)] {
        rig.with_pr(title, pr);
    }
    let fix = ticket(&rig.store, "fix", &[]).id;
    rig.store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    rig.shared.lock().release.insert(
        REPO.to_string(),
        crate::service::hold::Release::Red(crate::service::hold::RedRun {
            run: 1,
            url: "https://example.test/run/1".to_string(),
            failed: vec!["publish".to_string()],
            since: Timestamp(1_000_000),
        }),
    );
    assert_eq!(rig.admit(fix), Err(held(3, 3)));
    rig.shared.lock().red.insert(REPO.to_string());
    assert_eq!(rig.admit(fix), Ok(rig.config.service.host.clone()));
}

/// The limit is the lane caps of the connected hosts serving the repo,
/// read each time: a worker that disconnects takes its lanes out of it.
#[test]
fn a_host_that_disconnects_lowers_the_limit_at_once() {
    let rig = rig("open-prs-disconnect", |config| {
        let service = config.service.host.clone();
        let mut remote = config.hosts[&service].clone();
        remote.worker_token = Some(PathBuf::from("token"));
        config.hosts.insert("far-host".to_string(), remote);
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("far-host", stream));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(1),
        jobs: None,
        repos: vec![REPO.to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(rig.shared.workers.insert(connection.clone()));
    for (title, pr) in [("a", 1), ("b", 2), ("c", 3)] {
        rig.with_pr(title, pr);
    }
    assert_eq!(rig.open_prs(), OpenPrs { open: 3, limit: 5 });

    assert!(rig.shared.workers.remove(&connection));
    assert_eq!(rig.open_prs(), OpenPrs { open: 3, limit: 3 });
    let new = ticket(&rig.store, "new", &[]).id;
    assert_eq!(rig.admit(new), Err(held(3, 3)));
}

/// `yard status` shows each repo's open ticket PRs against its limit.
#[test]
fn status_shows_open_prs_of_the_limit_for_each_repo() {
    let rig = rig("open-prs-status", |_| {});
    rig.with_pr("a", 1);
    let (value, text) =
        crate::service::server::status(&rig.config, &rig.clock, &rig.shared).unwrap();
    assert!(
        text.contains(&format!("repo {REPO}:\n  open PRs: 1 of 3")),
        "{text}"
    );
    let row = value["open_prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repo"] == REPO)
        .unwrap();
    assert_eq!(row["open"], 1);
    assert_eq!(row["limit"], 3);

    let key = format!("repos.{REPO}.open_pr_limit");
    crate::settings::set(
        &rig.config,
        &rig.store,
        &key,
        Some("1"),
        crate::store::ADMIN,
        "pace starts",
    )
    .unwrap();
    let (value, text) =
        crate::service::server::status(&rig.config, &rig.clock, &rig.shared).unwrap();
    assert!(
        text.contains(&format!("repo {REPO}:\n  open PRs: 1 of 1")),
        "{text}"
    );
    let row = value["open_prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repo"] == REPO)
        .unwrap();
    assert_eq!(row["limit"], 1);
    crate::settings::set(
        &rig.config,
        &rig.store,
        &key,
        None,
        crate::store::ADMIN,
        "restore",
    )
    .unwrap();
    let (value, text) =
        crate::service::server::status(&rig.config, &rig.clock, &rig.shared).unwrap();
    assert!(
        text.contains(&format!("repo {REPO}:\n  open PRs: 1 of 3")),
        "{text}"
    );
    let row = value["open_prs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repo"] == REPO)
        .unwrap();
    assert_eq!(row["limit"], 3);
}
