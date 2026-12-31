//! What spend counts, and which kind of work and which repo it belongs to
//! (console-api.md, "Reports"). Every record is placed around the local noon
//! or midnight of the test process's time zone.

use std::sync::Arc;

use rusqlite::params;

use super::*;
use crate::store::testing::{new_ticket, routing};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::TicketId;

const HOUR: i64 = 60 * 60 * 1000;
/// 2026-12-22 12:00 UTC.
const NOW: i64 = 20_809 * DAY_MS + 12 * HOUR;

/// flywheel runs widgets alone, surveyor runs gadgets and cogs, and chief
/// runs none.
fn store() -> Store {
    let mut routing = routing();
    for repo in ["example/gadgets", "example/cogs"] {
        routing
            .repo_roles
            .insert(repo.to_string(), "surveyor".to_string());
    }
    Store::in_memory(Arc::new(FakeClock::new(Timestamp(NOW))))
        .unwrap()
        .with_routing(routing)
}

fn ticket(store: &Store, repo: &str) -> i64 {
    let mut new = new_ticket("a", &[]);
    new.repo = repo.to_string();
    store.new_ticket(&new).unwrap().id.0
}

/// A job of `kind` on `ticket` that ended now.
fn job(store: &Store, ticket: i64, kind: &str, cost: Option<f64>) {
    let run = store.start_run(TicketId(ticket), "box").unwrap();
    let job = store
        .new_job(run, TicketId(ticket), JobKind::Build)
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE jobs SET kind = ?2, ended_at = ?3, cost_usd = ?4 WHERE id = ?1",
            params![job.id.0, kind, NOW, cost],
        )
        .unwrap();
}

/// A helper job that ended now: of `parent` or of a caller, placed on
/// `slot_repo` or editing `edit_repo`.
fn helper(
    store: &Store,
    parent: Option<i64>,
    slot_repo: Option<&str>,
    edit_repo: Option<&str>,
    cost: Option<f64>,
) {
    let edit = edit_repo.map(|repo| serde_json::json!({"repo": repo}).to_string());
    store
        .conn
        .execute(
            "INSERT INTO jobs (parent, caller, kind, key, started_at, ended_at,
                 slot_repo, edit, cost_usd)
             VALUES (?1, ?2, 'helper', 'h-' || (SELECT COUNT(*) FROM jobs), ?3, ?3, ?4, ?5, ?6)",
            params![
                parent,
                parent.is_none().then_some("chief"),
                NOW,
                slot_repo,
                edit,
                cost
            ],
        )
        .unwrap();
}

struct Ran<'a> {
    role: &'a str,
    ticket: Option<i64>,
    /// The earlier run it resumed, its own cost being its session's total.
    resumes: Option<i64>,
    started: Option<i64>,
    ended: i64,
    cost: Option<f64>,
}

impl Default for Ran<'_> {
    fn default() -> Self {
        Ran {
            role: "chief",
            ticket: None,
            resumes: None,
            started: Some(NOW),
            ended: NOW,
            cost: Some(1.0),
        }
    }
}

fn activation(store: &Store, ran: Ran) -> i64 {
    store
        .conn
        .query_row(
            "INSERT INTO activations (role, subject_kind, state, end_reason, queued_at,
                 started_at, ended_at, ticket, resumes, resumed, cost_usd, cost_per_session)
             VALUES (?1, 'improve', 'ended', 'settled', ?3, ?2, ?3, ?4, ?5, ?5 IS NOT NULL,
                 ?6, 1)
             RETURNING id",
            params![
                ran.role,
                ran.started,
                ran.ended,
                ran.ticket,
                ran.resumes,
                ran.cost
            ],
            |row| row.get(0),
        )
        .unwrap()
}

/// The range's spend of `repo`, or of all, by kind.
fn by_kind(store: &Store, repo: Option<&str>) -> (KindSpend, f64) {
    let figures = store.report_figures(7, repo).unwrap();
    let mut sum = KindSpend::default();
    let mut total = 0.0;
    for day in figures.days {
        total += day.spend_usd;
        let of = day.spend_by_kind;
        sum.build += of.build;
        sum.fix += of.fix;
        sum.review += of.review;
        sum.prepare += of.prepare;
        sum.roles += of.roles;
        sum.other += of.other;
    }
    (sum, total)
}

fn spent(store: &Store, repo: Option<&str>) -> f64 {
    by_kind(store, repo).1
}

#[test]
fn every_kind_has_its_part_and_the_parts_add_up() {
    let store = store();
    let id = ticket(&store, "example/widgets");
    // Powers of two, so each part names the jobs in it.
    let kinds = [
        "build",
        "fix",
        "review",
        "review-behaviour",
        "verify",
        "questions",
        "diagnose",
        "plan",
        "plan-verify",
        "mystery",
    ];
    for (n, kind) in kinds.into_iter().enumerate() {
        job(&store, id, kind, Some(f64::from(1 << n)));
    }
    helper(&store, None, None, None, Some(1024.0));
    activation(
        &store,
        Ran {
            cost: Some(2048.0),
            ..Ran::default()
        },
    );

    let (parts, total) = by_kind(&store, None);
    assert_eq!(
        parts,
        KindSpend {
            build: 1.0,
            fix: 2.0,
            review: f64::from(4 + 8 + 16),
            prepare: f64::from(32 + 64 + 128 + 256),
            roles: f64::from(1024 + 2048),
            other: 512.0,
        }
    );
    assert_eq!(total, 4095.0);
}

#[test]
fn spend_belongs_to_one_repo_or_is_not_tied() {
    let store = store();
    let widget = ticket(&store, "example/widgets");
    let gadget = ticket(&store, "example/gadgets");
    let gone = ticket(&store, "example/gone");
    let of = |role, ticket, cost| Ran {
        role,
        ticket,
        cost: Some(cost),
        ..Ran::default()
    };

    job(&store, widget, "build", Some(1.0));
    job(&store, gadget, "build", Some(2.0));
    // A repo the config no longer names cannot be chosen.
    job(&store, gone, "build", Some(4.0));
    // An activation: its ticket's repo, over its role's; else the one repo
    // its role runs; else none, for a role that runs two or none.
    activation(&store, of("flywheel", Some(gadget), 8.0));
    let flywheel = activation(&store, of("flywheel", None, 16.0));
    activation(&store, of("surveyor", None, 32.0));
    let chief = activation(&store, of("chief", None, 64.0));
    // A helper: its row's repo, over its parent's; else its parent's; else
    // none.
    helper(
        &store,
        Some(flywheel),
        Some("example/cogs"),
        None,
        Some(128.0),
    );
    helper(&store, None, None, Some("example/gadgets"), Some(256.0));
    helper(&store, Some(flywheel), None, None, Some(512.0));
    helper(&store, None, None, None, Some(1024.0));
    helper(&store, Some(chief), None, None, Some(2048.0));

    let widgets = spent(&store, Some("example/widgets"));
    let gadgets = spent(&store, Some("example/gadgets"));
    let cogs = spent(&store, Some("example/cogs"));
    assert_eq!(widgets, f64::from(1 + 16 + 512));
    assert_eq!(gadgets, f64::from(2 + 8 + 256));
    assert_eq!(cogs, 128.0);
    let all = store.report_figures(7, None).unwrap();
    assert_eq!(all.not_tied_usd, f64::from(4 + 32 + 64 + 1024 + 2048));
    assert_eq!(
        widgets + gadgets + cogs + all.not_tied_usd,
        spent(&store, None)
    );
    let one = store.report_figures(7, Some("example/cogs")).unwrap();
    assert_eq!(one.not_tied_usd, 0.0);
    let (parts, _) = by_kind(&store, Some("example/widgets"));
    assert_eq!((parts.build, parts.roles), (1.0, 528.0));
}

#[test]
fn a_resumed_sessions_running_total_counts_once() {
    let store = store();
    let run = |resumes, cost| {
        activation(
            &store,
            Ran {
                resumes,
                cost,
                ..Ran::default()
            },
        )
    };
    let first = run(None, Some(2.0));
    let second = run(Some(first), Some(5.0));
    // A run with no cost neither counts nor resets the total.
    let third = run(Some(second), None);
    run(Some(third), Some(9.0));

    assert_eq!(spent(&store, None), 9.0);
    assert_eq!(store.report_figures(7, None).unwrap().jobs_without_cost, 1);
}

#[test]
fn an_activation_that_ran_with_no_cost_is_counted_and_a_check_is_not() {
    let store = store();
    let id = ticket(&store, "example/widgets");
    job(&store, id, "build", None);
    job(&store, id, "check", None);
    let ran = |role, started| Ran {
        role,
        started,
        cost: None,
        ..Ran::default()
    };
    activation(&store, ran("flywheel", Some(NOW)));
    activation(&store, ran("chief", Some(NOW)));
    // Settled in the queue: it never started.
    activation(&store, ran("chief", None));

    let count = |repo| store.report_figures(7, repo).unwrap().jobs_without_cost;
    assert_eq!(count(None), 3);
    assert_eq!(count(Some("example/widgets")), 2);
}

#[test]
fn an_activation_counts_the_day_it_ended() {
    let store = store();
    let today = local_date(Timestamp(NOW));
    // The first millisecond of today.
    let midnight = (NOW - 36 * HOUR..=NOW)
        .step_by((HOUR / 4) as usize)
        .find(|at| local_date(Timestamp(*at)) == today)
        .unwrap();
    for (ended, cost) in [(midnight - 1, 1.0), (midnight, 2.0)] {
        activation(
            &store,
            Ran {
                started: Some(midnight - HOUR),
                ended,
                cost: Some(cost),
                ..Ran::default()
            },
        );
    }

    let days = store.report_figures(7, None).unwrap().days;
    assert_eq!((days[5].spend_usd, days[6].spend_usd), (1.0, 2.0));
}

/// The figures a live page reads (contracts.md, "Query views for figures")
/// are those Reports and System show, for a role as for the owner.
#[test]
fn a_pages_spend_merges_and_quota_are_those_the_console_shows() {
    let path = crate::store::testing::temp_path("page-figures.db");
    let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(NOW)))).unwrap();
    let id = ticket(&store, "example/widgets");
    for kind in [
        "build",
        "fix",
        "review",
        "review-behaviour",
        "verify",
        "questions",
        "diagnose",
        "plan",
        "plan-verify",
        "helper",
    ] {
        job(&store, id, kind, Some(1.0));
    }
    job(&store, id, "build", None);
    job(&store, id, "check", None);
    let run = |resumes, started, cost| {
        activation(
            &store,
            Ran {
                resumes,
                started,
                cost,
                ..Ran::default()
            },
        )
    };
    let first = run(None, Some(NOW), Some(2.0));
    let second = run(Some(first), Some(NOW), None);
    run(Some(second), Some(NOW), Some(9.0));
    run(None, None, None);
    for at in [NOW, NOW + 1] {
        store
            .conn
            .execute(
                "INSERT INTO events (ticket_id, name, payload, at)
                 VALUES (?1, 'merge.done', '{}', ?2)",
                params![id, at],
            )
            .unwrap();
    }
    let reading = |provider: &str, label: Option<&str>| crate::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(40),
        resets_at: Some(Timestamp(NOW + HOUR)),
        at: Timestamp(NOW),
        source: "feed".to_string(),
        service: label.map(|_| "Claude".to_string()),
        label: label.map(str::to_string),
        period_minutes: None,
        left_hundredths: None,
    };
    store
        .set_feed_readings(&[
            reading("claude", None),
            reading("claude#weekly", Some("Weekly")),
            reading("other#daily", None),
        ])
        .unwrap();

    let role = store.with_caller("flywheel");
    let rows = |sql: &str| serde_json::json!(role.query(sql).unwrap().rows);
    let today = local_date(Timestamp(NOW));
    assert_eq!(
        rows(
            "SELECT day, work, sum(cost_usd), sum(no_cost) FROM spend
             GROUP BY day, work ORDER BY work"
        ),
        serde_json::json!([
            [today, "build", 1.0, 1],
            [today, "fix", 1.0, 0],
            [today, "prepare", 4.0, 0],
            [today, "review", 3.0, 0],
            // The helper's 1 and the session's total of 9.
            [today, "roles", 10.0, 1],
        ])
    );
    let (kinds, total) = by_kind(&role, None);
    assert_eq!((kinds.prepare, kinds.roles, total), (4.0, 10.0, 19.0));
    assert_eq!(role.report_figures(7, None).unwrap().jobs_without_cost, 2);
    assert_eq!(
        rows("SELECT day, ticket, repo, at FROM merges"),
        serde_json::json!([[today, id, "example/widgets", NOW]])
    );
    assert_eq!(
        rows("SELECT service, quota, percent_left, resets_at, read_at FROM quota ORDER BY service"),
        serde_json::json!([
            ["Claude", "Weekly", 40, NOW + HOUR, NOW],
            ["other", "daily", 40, NOW + HOUR, NOW],
        ])
    );
    for raw in [
        "SELECT * FROM quota_readings",
        // A subquery named like the view is not the view.
        "WITH quota AS (SELECT * FROM main.quota_readings) SELECT * FROM quota",
    ] {
        let refused = role.query(raw).unwrap_err().to_string();
        assert!(refused.contains("quota_readings"), "{raw}: {refused}");
    }
    // A query may still give a subquery one of these names.
    assert_eq!(
        rows("WITH spend AS (SELECT 7 AS n) SELECT n FROM spend"),
        serde_json::json!([[7]])
    );
}
