//! Actions job metadata stays immutable across repeated reads.

use super::*;

#[test]
fn successful_jobs_are_cached_but_missing_jobs_and_new_ids_are_read() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/jobs/51",
            200,
            r#"{"run_id":9,"run_attempt":1,"labels":["linux"]}"#,
        ),
        reply("GET /repos/example/widgets/actions/jobs/52", 404, ""),
        reply(
            "GET /repos/example/widgets/actions/jobs/52",
            200,
            r#"{"run_id":9,"run_attempt":2,"labels":["macos"]}"#,
        ),
    ]);
    let h = harness(&stub, "job-cache");
    let first = h.code_host.job_run(REPO, 51).unwrap();
    let other = LiveGitHub::new(
        live_config(&stub, h.key.to_path_buf()),
        h.clock.clone(),
        Box::new(|_, _| Ok(())),
    )
    .with_cache(h.code_host.cache.clone());
    assert_eq!(first, other.job_run(REPO, 51).unwrap());
    assert_eq!(h.code_host.job_run(REPO, 52).unwrap(), (None, None));
    let rerun = h.code_host.job_run(REPO, 52).unwrap();
    assert_eq!(rerun.0.unwrap().attempt, 2);
    assert_eq!(rerun.1.as_deref(), Some("macos"));
    assert_eq!(
        stub.lines()
            .iter()
            .filter(|line| line.contains("/actions/jobs/"))
            .count(),
        3
    );
}

#[test]
fn job_errors_are_not_kept_and_successful_answers_have_a_size_cap() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/jobs/51",
            403,
            r#"{"message":"unavailable"}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/51",
            200,
            r#"{"run_id":9,"run_attempt":1,"labels":[]}"#,
        ),
    ]);
    let h = harness(&stub, "job-cache-bound");
    assert!(h.code_host.job_run(REPO, 51).is_err());
    assert!(h.code_host.caches().jobs.is_empty());
    for id in 100..10_100 {
        h.code_host.caches().jobs.insert(
            (REPO.to_string(), id),
            (RunAttempt { run: 9, attempt: 1 }, None),
        );
    }
    assert!(h.code_host.job_run(REPO, 51).unwrap().0.is_some());
    assert_eq!(h.code_host.caches().jobs.len(), 10_000);
    assert!(
        h.code_host
            .caches()
            .jobs
            .contains_key(&(REPO.to_string(), 51))
    );
    assert_eq!(
        stub.lines()
            .iter()
            .filter(|line| line.contains("/actions/jobs/"))
            .count(),
        2
    );
}
