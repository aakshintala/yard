//! Request counts for unchanged main answers and hourly history discovery.

use super::*;
use std::sync::Mutex;

#[test]
fn finished_run_rereads_checks_when_head_was_unfinished() {
    let reads = Arc::new(Mutex::new(0));
    let seen = reads.clone();
    let stub = Stub::serve(move |line| {
        if line.ends_with("/installation") {
            return installation();
        }
        if line.starts_with("POST /app/installations/") {
            return token(1);
        }
        if line.contains("/commits/main/status?per_page=1") {
            return reply("", 200, r#"{"sha":"head","statuses":[]}"#);
        }
        if line.contains("/actions/runs?") {
            let runs = if line.contains("head_sha=") {
                vec![json!({"head_sha":"head","status":"in_progress","conclusion":null})]
            } else {
                // A newer cancelled run gives no result.
                vec![
                    json!({"id":201,"workflow_id":2,"head_sha":"later","status":"completed","conclusion":"cancelled","run_attempt":1}),
                    json!({"id":200,"workflow_id":2,"head_sha":"head","status":"completed","conclusion":"failure","run_attempt":1}),
                ]
            };
            return reply("", 200, &json!({"workflow_runs":runs}).to_string());
        }
        if line.contains("/check-runs?") {
            let mut n = seen.lock().unwrap();
            *n += 1;
            return if *n == 1 {
                reply("", 200, r#"{"check_runs":[]}"#)
            } else {
                reply(
                    "",
                    200,
                    r#"{"check_runs":[{"id":51,"name":"test","status":"completed","conclusion":"failure","app":{"slug":"github-actions"}}]}"#,
                )
            };
        }
        if line.contains("/status?") {
            return reply("", 200, r#"{"statuses":[]}"#);
        }
        if line.contains("/attempts/1/jobs") {
            let job = json!({"id":51,"name":"test","status":"completed","conclusion":"failure"});
            return reply("", 200, &json!({"jobs":[job]}).to_string());
        }
        if line.contains("/actions/jobs/51/logs") {
            return reply("", 200, "test widgets::on_main ... FAILED");
        }
        if line.contains("/actions/jobs/") {
            return reply(
                "",
                200,
                r#"{"run_id":200,"run_attempt":1,"labels":["linux"]}"#,
            );
        }
        reply("", 599, line)
    });
    let h = harness(&stub, "finished-after-head-read");
    let first = h.code_host.main_reading(REPO).finished.unwrap();
    assert_eq!(first[0].failed.len(), 1);
    let second = h.code_host.main_reading(REPO).finished.unwrap();
    assert_eq!(
        second[0].failed.len(),
        1,
        "the cached attempt retains its failure"
    );
    let asked = stub.lines().len();
    let kept = h.code_host.last_finished_run(REPO).unwrap().unwrap();
    assert_eq!(kept[0].failed[0].name, "test");
    assert_eq!(stub.lines().len(), asked, "the kept read asks for nothing");

    // A finished attempt's failed logs are read once.
    let logs = || h.code_host.finished_run_logs(REPO, &kept[0].commit, 200, 1);
    let read = logs().unwrap();
    assert_eq!(read[0].log, "test widgets::on_main ... FAILED");
    let asked = stub.lines().len();
    assert_eq!(logs().unwrap(), read);
    assert_eq!(stub.lines().len(), asked);
}

#[test]
fn main_history_is_hourly_and_selected_attempt_failures_are_cached() {
    let phase = Arc::new(Mutex::new(0));
    let read = phase.clone();
    let stub = Stub::serve(move |line| {
        let phase = *read.lock().unwrap();
        if line.ends_with("/installation") {
            return installation();
        }
        if line.starts_with("POST /app/installations/") {
            return token(1);
        }
        if line.contains("/commits/main/status?per_page=1") {
            return reply("", 200, r#"{"sha":"head","statuses":[]}"#);
        }
        if line.contains("/actions/runs?") {
            if line.contains("head_sha=") {
                return reply("", 200, r#"{"workflow_runs":[]}"#);
            }
            let runs = if line.ends_with("page=2") {
                vec![
                    json!({"id":200,"workflow_id":2,"head_sha":"old","status":"completed",
                    "conclusion":"failure","run_attempt":1}),
                ]
            } else {
                let mut runs: Vec<_> = (300..400)
                    .map(|id| {
                        json!({"id":id,"workflow_id":1,
                    "head_sha":"head","status":"in_progress","conclusion":null})
                    })
                    .collect();
                if phase > 0 {
                    runs[0] = json!({"id":200,"workflow_id":2,"head_sha":"old","status":"completed",
                        "conclusion":"failure","run_attempt":2});
                }
                runs
            };
            return reply("", 200, &json!({"workflow_runs":runs}).to_string());
        }
        if line.contains("/commits/old/check-runs?") {
            let id = if phase == 0 { 51 } else { 52 };
            return reply(
                "",
                200,
                &json!({"check_runs":[{"id":id,"name":"test","status":"completed",
                "conclusion":"failure","app":{"slug":"github-actions"}}]})
                .to_string(),
            );
        }
        if line.contains("/check-runs?") {
            return reply("", 200, r#"{"check_runs":[]}"#);
        }
        if line.contains("/status?") {
            return reply("", 200, r#"{"statuses":[]}"#);
        }
        if line.contains("/actions/jobs/") {
            return reply(
                "",
                200,
                &json!({"run_id":200,"run_attempt":if phase == 0 {1} else {2},
                "labels":["linux"]})
                .to_string(),
            );
        }
        reply("", 599, line)
    });
    let h = harness(&stub, "steady-main-history");
    let first = h.code_host.main_reading(REPO);
    assert!(first.ci.is_ok(), "{:?}", first.ci);
    assert_eq!(first.finished.unwrap()[0].failed[0].run.unwrap().attempt, 1);
    let before = stub.lines().len();
    // A new adapter shares both the history and immutable job caches.
    let second = LiveGitHub::new(
        live_config(&stub, h.key.to_path_buf()),
        h.clock.clone(),
        Box::new(|_, _| Ok(())),
    )
    .with_cache(h.code_host.cache.clone());
    let next = second.main_reading(REPO);
    assert_eq!(next.finished.unwrap()[0].failed.len(), 1);
    let calls = stub.lines();
    let delta = &calls[before..];
    assert_eq!(
        delta
            .iter()
            .filter(|line| line.contains("/actions/runs?") && !line.contains("head_sha="))
            .count(),
        1
    );
    assert!(
        !delta
            .iter()
            .any(|line| line.contains("/commits/old/") || line.contains("/actions/jobs/"))
    );
    assert_eq!(
        delta
            .iter()
            .filter(|line| line.contains("/commits/main/status?"))
            .count(),
        1
    );
    // An old workflow's rerun appears on page one with a new attempt and job.
    *phase.lock().unwrap() = 1;
    let rerun = second.main_reading(REPO).finished.unwrap();
    assert_eq!(rerun[0].failed[0].run.unwrap().attempt, 2);
    assert_eq!(
        stub.lines()
            .iter()
            .filter(|line| line.contains("/actions/jobs/"))
            .count(),
        2
    );
    let before = stub.lines().len();
    h.clock.advance(Duration::from_secs(3600));
    second.main_reading(REPO).finished.unwrap();
    assert!(
        stub.lines()[before..]
            .iter()
            .any(|line| line.ends_with("page=2"))
    );
}
