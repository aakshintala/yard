//! Review runners, the review worker and refused harnesses.

use super::*;

/// `git rev-parse HEAD` in `dir`.
fn head_of(dir: &Path) -> String {
    let output = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// Identities 6: the review runner fetches the head a review order names
/// into a checkout of its own, each directory of it 0700, and checks it
/// out detached; the next order on the ticket moves it to the new head. A
/// lane host's runner takes no review order, and a commit that is not a
/// sha is refused before git runs.
#[test]
fn a_review_runner_fetches_the_head_into_a_private_checkout_of_its_own() {
    use crate::ports::job_runner::LaneToken;
    use crate::ports::job_runner::live::ReviewOrder;
    use crate::types::CommitSha;
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("review-checkout");
    let dir = &dir.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let commit = |message: &str| {
        git(
            &origin,
            &[
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=yard-test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        head_of(&origin)
    };
    let first = commit("one");
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    let runner = runner::Runner::new(config.clone());
    let order = |sha: &str| Order {
        kind: JobKind::Review,
        check: None,
        review: Some(ReviewOrder {
            repo: "o/r".to_string(),
            commit: CommitSha(sha.to_string()),
            base_branch: "main".to_string(),
            wip_ref: None,
            bundle: None,
            published: true,
            fetch_token: Some(LaneToken("yard-test-fetch-token".to_string())),
            nonce: None,
        }),
        ..check_order(Path::new(""))
    };
    let checkout = |sha: &str| {
        let order = order(sha);
        runner.review_checkout(&order, order.review.as_ref().unwrap())
    };

    let ordered = checkout(&first).unwrap();
    let at = config.worktrees.join("o/r/t-1");
    assert_eq!(ordered.worktree, at);
    assert_eq!(ordered.token, None);
    assert_eq!(head_of(&at), first);
    for private in [
        config.worktrees.clone(),
        at.join("../.."),
        at.join(".."),
        at.clone(),
    ] {
        let mode = fs::metadata(&private).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", private.display());
    }

    // A previous review's job leaves a hook and a setting in `.git`, and a
    // file beside it: the next checkout runs neither and keeps neither.
    let planted = dir.join("hook-ran");
    let hook = at.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", planted.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    git(&at, &["config", "core.hooksPath", ".git/hooks"]);
    fs::write(at.join("left-behind"), "x").unwrap();

    let second = commit("two");
    checkout(&second).unwrap();
    assert_eq!(head_of(&at), second);
    assert!(!planted.exists(), "the left-over hook ran");
    assert!(!hook.exists());
    assert!(!at.join("left-behind").exists());
    let config_text = fs::read_to_string(at.join(".git/config")).unwrap();
    assert!(!config_text.contains("hooksPath"), "{config_text}");

    let refused = checkout("--upload-pack=touch").unwrap_err().to_string();
    assert!(refused.contains("is not a commit"), "{refused}");
    let lane = runner::Runner::new(worker_config(dir, "127.0.0.1:1", RIGHT));
    let order = order(&second);
    let refused = lane
        .review_checkout(&order, order.review.as_ref().unwrap())
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no review order"), "{refused}");
}

/// ci-throughput.md section 2: a head no job has pushed to a branch yet is
/// on `refs/yard/wip/<branch>` alone; the review runner takes it from there
/// when the ref is at the ordered commit, and refuses it otherwise.
#[test]
fn a_review_runner_reads_an_unpushed_head_from_its_wip_ref_only_when_it_is_the_ordered_commit() {
    use crate::ports::job_runner::live::ReviewOrder;
    use crate::types::CommitSha;
    let dir = temp_dir("review-wip");
    let dir = &dir.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    let commit = |message: &str| {
        git(
            &origin,
            &[
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=yard-test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        head_of(&origin)
    };
    let base = commit("base");
    // The unpushed head is on no branch: only the wip ref holds it.
    let unpushed = commit("built");
    let wip = "refs/yard/wip/yard/t-1";
    git(&origin, &["update-ref", wip, &unpushed]);
    git(&origin, &["reset", "--quiet", "--hard", &base]);
    git(&origin, &["gc", "--quiet", "--prune=now"]);
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    let runner = runner::Runner::new(config.clone());
    let checkout = |sha: &str, wip_ref: Option<&str>, published: bool| {
        let order = Order {
            kind: JobKind::Review,
            check: None,
            review: Some(ReviewOrder {
                repo: "o/r".to_string(),
                commit: CommitSha(sha.to_string()),
                base_branch: "main".to_string(),
                wip_ref: wip_ref.map(str::to_string),
                bundle: None,
                published,
                fetch_token: None,
                nonce: None,
            }),
            ..check_order(Path::new(""))
        };
        runner.review_checkout(&order, order.review.as_ref().unwrap())
    };

    // Only the wip ref holds the head, and it is at the ordered commit.
    let made = checkout(&unpushed, Some(wip), false).unwrap();
    assert_eq!(head_of(&made.worktree), unpushed);
    // A wip ref at another commit is not the ordered head: refused.
    let ordered = "0123456789abcdef0123456789abcdef01234567";
    let refused = checkout(ordered, Some(wip), false).unwrap_err().to_string();
    assert!(refused.contains("unpublished"), "{refused}");
    // A published head the remote has none of fails at the fetch.
    let refused = checkout(ordered, Some(wip), true).unwrap_err().to_string();
    assert!(refused.contains("git fetch"), "{refused}");

    // D-859-9: the remote serves any commit it holds by its sha, so the
    // ordered head below is fetchable. An unpublished head still fails when
    // its wip ref is at a descendant, or is missing: a host error, never a
    // fetch by sha.
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    git(&origin, &["checkout", "--quiet", "--detach", &unpushed]);
    let descendant = commit("built again");
    git(&origin, &["update-ref", wip, &descendant]);
    git(&origin, &["checkout", "--quiet", "main"]);
    let moved = checkout(&unpushed, Some(wip), false)
        .unwrap_err()
        .to_string();
    assert!(moved.contains("unpublished"), "{moved}");
    git(&origin, &["update-ref", "-d", wip]);
    let missing = checkout(&unpushed, Some(wip), false)
        .unwrap_err()
        .to_string();
    assert!(missing.contains("unpublished"), "{missing}");
    // The same order for a head a push already published is fetched by its
    // sha, which the remote still holds.
    let made = checkout(&unpushed, Some(wip), true).unwrap();
    assert_eq!(head_of(&made.worktree), unpushed);
}

/// A kept workflow save is reviewable even when no wip ref was pushed.
#[test]
fn review_reads_a_kept_head_without_a_remote_wip_ref() {
    use crate::ports::job_runner::live::ReviewOrder;
    use base64::{Engine, engine::general_purpose::STANDARD};
    let temp = temp_dir("review-kept");
    let dir = &temp.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    let commit = |repo: &Path, message: &str| {
        git(
            repo,
            &[
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=yard-test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        head_of(repo)
    };
    commit(&origin, "base");
    let kept = dir.join("kept");
    git(
        dir,
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            kept.to_str().unwrap(),
        ],
    );
    let head = commit(&kept, "workflow change");
    git(&kept, &["update-ref", "refs/yard/bundle/t-1", &head]);
    let bundle = dir.join("kept.bundle");
    git(
        &kept,
        &[
            "bundle",
            "create",
            bundle.to_str().unwrap(),
            "refs/yard/bundle/t-1",
        ],
    );
    let review: ReviewOrder = serde_json::from_value(serde_json::json!({
        "repo": "o/r", "commit": head, "base_branch": "main",
        "wip_ref": "refs/yard/wip/yard/t-1", "published": false,
        "bundle": STANDARD.encode(fs::read(&bundle).unwrap())
    }))
    .unwrap();
    let mut config = worker_config(dir, "127.0.0.1:1", RIGHT);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    let runner = runner::Runner::new(config);
    let order = Order {
        kind: JobKind::Review,
        check: None,
        review: Some(review),
        ..check_order(Path::new(""))
    };
    let made = runner
        .review_checkout(&order, order.review.as_ref().unwrap())
        .unwrap();
    assert_eq!(head_of(&made.worktree), head);
    // A corrupt or different bundle must stop before any review starts.
    let mut bad = order.clone();
    bad.review.as_mut().unwrap().bundle = Some(STANDARD.encode(b"not a bundle"));
    assert!(
        runner
            .review_checkout(&bad, bad.review.as_ref().unwrap())
            .is_err()
    );
    let other = commit(&kept, "another commit");
    git(&kept, &["update-ref", "refs/yard/bundle/t-1", &other]);
    fs::remove_file(&bundle).unwrap();
    git(
        &kept,
        &[
            "bundle",
            "create",
            bundle.to_str().unwrap(),
            "refs/yard/bundle/t-1",
        ],
    );
    bad.review.as_mut().unwrap().bundle = Some(STANDARD.encode(fs::read(&bundle).unwrap()));
    assert!(
        runner
            .review_checkout(&bad, bad.review.as_ref().unwrap())
            .is_err()
    );
}

/// `docs/design/pipeline.md`, P4: a review job the review worker's runner
/// launches has in its environment the reviewer job's token `yardd` minted
/// for it, and never the review worker's own token.
#[test]
fn a_review_job_holds_its_reviewer_token_and_never_the_review_workers() {
    use crate::ports::job_runner::LaneToken;
    use crate::ports::job_runner::live::ReviewOrder;
    use crate::types::CommitSha;
    const WORKER: &str = "yard_worker_review_secret";
    const REVIEWER: &str = "yard_reviewer_for_this_job";
    let dir = temp_dir("review-env");
    let dir = &dir.0;
    let origin = dir.join("remote/o/r");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    git(
        &origin,
        &[
            "-c",
            "user.name=yard test",
            "-c",
            "user.email=yard-test@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "one",
        ],
    );
    let sha = head_of(&origin);
    let env = dir.join("job-env.txt");
    let claude = dir.join("bin/claude");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    fs::write(
        &claude,
        format!(
            "#!/bin/sh\nenv > {env:?}\nprintf '%s\\n' '{{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s-1\",\"result\":\"done\"}}'\n"
        ),
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&claude, mode).unwrap();
    let mut config = worker_config(dir, "127.0.0.1:1", WORKER);
    config.review = true;
    config.remote = Some(dir.join("remote").display().to_string());
    config.url = Some("http://127.0.0.1:1".to_string());
    grant_lease(&config, 3_600);
    let runner = Arc::new(runner::Runner::new(config.clone()));
    let order = Order {
        kind: JobKind::Review,
        check: None,
        model: Some("m".to_string()),
        prompt: Some("Review it.".to_string()),
        harness: Some(crate::ports::job_runner::live::HarnessOrder {
            name: "claude".to_string(),
            program: claude.display().to_string(),
            model: "m".to_string(),
            effort: None,
            idle_secs: 60,
            tool_idle_secs: 60,
            session_log: Default::default(),
            carries_env: true,
        }),
        review: Some(ReviewOrder {
            repo: "o/r".to_string(),
            commit: CommitSha(sha),
            base_branch: "main".to_string(),
            wip_ref: None,
            bundle: None,
            published: true,
            fetch_token: Some(LaneToken("yard-test-fetch-token".to_string())),
            nonce: None,
        }),
        ..check_order(Path::new(""))
    };
    let key = "t-1-review-1000-1";
    runner
        .launch_if(
            key,
            &order,
            Some(REVIEWER.to_string()),
            Instant::now(),
            || true,
        )
        .unwrap();
    // Another test's variable may hold bytes that are not UTF-8.
    let read_env = || String::from_utf8_lossy(&fs::read(&env).unwrap_or_default()).into_owned();
    wait_until("the review job to run", || read_env().contains("YARD_JOB="));
    let text = read_env();
    assert!(
        text.lines()
            .any(|line| line == format!("YARD_TOKEN={REVIEWER}")),
        "{text}"
    );
    assert!(
        text.lines().any(|line| line == format!("YARD_JOB={key}")),
        "{text}"
    );
    assert!(!text.contains(WORKER), "{text}");
}

/// Identities 6, section 1: a review worker with no network API asks yardd's
/// socket for its fetch token, with its own token; with neither it says so.
#[test]
fn a_review_worker_with_no_url_asks_the_socket_for_its_fetch_token() {
    use std::os::unix::net::UnixListener;
    let dir = temp_dir("fetch-socket");
    let mut config = worker_config(&dir.0, "127.0.0.1:1", RIGHT);
    config.review = true;
    let job = "t-1-review-1-1";
    let none = super::super::fetch_token_from(&config, "the-review-token", "o/r", job).unwrap_err();
    assert!(none.to_string().contains("neither"), "{none}");

    let socket = PathBuf::from(format!("/tmp/yr-fetch-{}.sock", std::process::id()));
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    config.socket = Some(socket);
    let asked = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let request: crate::service::server::Request = serde_json::from_str(&line).unwrap();
        let answer = crate::cli::Output {
            value: serde_json::Value::Null,
            text: "ghs_fetch\n".to_string(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        };
        let mut stream = stream;
        let response = crate::service::server::Response::Ok(answer);
        writeln!(stream, "{}", serde_json::to_string(&response).unwrap()).unwrap();
        request
    });
    let issued = super::super::fetch_token_from(&config, "the-review-token", "o/r", job).unwrap();
    assert_eq!(issued, "ghs_fetch");
    let request = asked.join().unwrap();
    let _ = fs::remove_file(config.socket.as_ref().unwrap());
    assert_eq!(request.token.as_deref(), Some("the-review-token"));
    assert!(matches!(
        request.command,
        crate::cli::Command::GhToken(crate::cli::GhTokenArgs { repo, workflows: false, read_only: false, job: Some(named) })
            if repo == "o/r" && named == job
    ));
}

/// Identities 6: the router tells what a check runs from its lane runner, so
/// local-check receipts go on once trust is on.
#[test]
fn the_review_router_reads_the_check_command_from_its_lane_runner() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-check");
    let lanes = FakeJobRunner::new();
    lanes.use_check_command(Some(&["cargo test", "A=1"]));
    let config = yard_config(&dir.0, "127.0.0.1:1");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    assert_eq!(
        router.check_command(),
        Some(vec!["cargo test".to_string(), "A=1".to_string()])
    );
}

/// ci-throughput.md section 2: the review worker's order names the ticket's
/// wip ref, where a head not yet pushed to its branch is saved.
#[test]
fn a_review_order_names_the_wip_ref_the_head_is_saved_under() {
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("review-order-wip");
    let config = yard_config(&dir.0, "127.0.0.1:1");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let runner = RemoteJobRunner {
        workers: Arc::new(Workers::default()),
        host: REVIEW_WORKER.to_string(),
        lane_token: Arc::new(|_| Ok(None)),
        policy,
        review: Some("example/widgets".to_string()),
        order_review: None,
        send_mid_run: true,
    };
    let (store, _clock) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let mut spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        head: Some(crate::types::CommitSha("0123456789abcdef".to_string())),
        builds: None,
        ticket: id,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Review,
        worktree: dir.0.join("lane"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let mut order = check_order(Path::new("lane"));
    runner.for_review(&mut order, &spec, "key").unwrap();
    let review = order.review.unwrap();
    assert_eq!(review.wip_ref, Some(format!("refs/yard/wip/yard/{id}")));
    assert!(review.bundle.is_none());

    // A kept save is sent only for its unpublished head; a lost ref fails
    // with its name rather than silently sending an unusable wip order.
    let origin = dir.0.join("remote/example/widgets");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    git(
        &origin,
        &[
            "-c",
            "user.name=yard test",
            "-c",
            "user.email=yard-test@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "base",
        ],
    );
    let clone = config.clones.join("example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        &dir.0,
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    git(
        &clone,
        &[
            "-c",
            "user.name=yard test",
            "-c",
            "user.email=yard-test@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "kept",
        ],
    );
    let head = head_of(&clone);
    let kept_ref = format!("refs/yard/kept/yard/{id}");
    git(&clone, &["update-ref", &kept_ref, &head]);
    spec.head = Some(crate::types::CommitSha(head.clone()));
    spec.lane.head_kept = true;
    let mut order = check_order(Path::new("lane"));
    runner.for_review(&mut order, &spec, "key").unwrap();
    assert!(order.review.as_ref().unwrap().bundle.is_some());
    let mut worker = worker_config(&dir.0, "127.0.0.1:1", RIGHT);
    worker.review = true;
    worker.remote = Some(dir.0.join("remote").display().to_string());
    let checkout = runner::Runner::new(worker)
        .review_checkout(&order, order.review.as_ref().unwrap())
        .unwrap();
    assert_eq!(head_of(&checkout.worktree), head);
    git(&clone, &["update-ref", "-d", &kept_ref]);
    let error = runner
        .for_review(&mut order, &spec, "key")
        .unwrap_err()
        .to_string();
    assert!(error.contains(&kept_ref), "{error}");
    spec.lane.head_published = true;
    runner.for_review(&mut order, &spec, "key").unwrap();
    assert!(order.review.unwrap().bundle.is_none());
}

/// Identities 6: the router says what its lane runner says of ending a job
/// through `yard job end`, so a build's no-result retry is not lost behind it.
#[test]
fn the_review_router_forwards_ends_through_tool_to_its_lane_runner() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-tool");
    let lanes = FakeJobRunner::new();
    let config = yard_config(&dir.0, "127.0.0.1:1");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    assert!(!router.ends_through_tool(JobKind::Build));
    lanes.through_tool();
    assert!(router.ends_through_tool(JobKind::Build));
}

/// Identities 6, D-63-1: `trust-on` during a pass takes effect at its next
/// launch, on the pass's own runner. A review launched before it is found,
/// waited on and stopped where it runs; one launched after goes to the
/// review worker, and so does the job whose row carries a launch's nonce.
#[test]
fn a_trust_on_during_a_pass_sends_the_next_review_to_the_review_worker() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::ReviewRouter;
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router-flip");
    let lanes = FakeJobRunner::new();
    let mut config = yard_config(&dir.0, "127.0.0.1:1");
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let before = store.new_job(run, id, JobKind::Review).unwrap();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(None)),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: None,
            send_mid_run: true,
        },
        store: &store,
    };
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        head: Some(crate::types::CommitSha("0123456789abcdef".to_string())),
        builds: None,
        ticket: id,
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Review,
        worktree: dir.0.join("lane"),
        brief: "Add the widget.".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    router.start(&before.key, &spec).unwrap();
    assert_eq!(lanes.started().len(), 1);
    assert_eq!(router.recorded_by(JobKind::Review), None);

    // A launch whose slot the caller counted on the review worker, with trust
    // off: refused as another route, and nothing starts. One counted on the
    // ticket's host goes through.
    let counted = store.new_job(run, id, JobKind::Review).unwrap();
    let refused = router
        .start_routed(&counted.key, &spec, Some(true))
        .unwrap_err();
    assert!(
        matches!(&refused, PortError::RateLimited { message, .. }
            if message == crate::ports::job_runner::remote::REROUTED),
        "{refused}"
    );
    assert_eq!(lanes.started().len(), 1);
    assert!(!store.to_review_worker(&counted.key).unwrap());
    router
        .start_routed(&counted.key, &spec, Some(false))
        .unwrap();
    assert_eq!(lanes.started().len(), 2);

    store.trust_reviews("admin").unwrap();
    // With trust on, a launch counted on the ticket's host is refused too,
    // before the worker is called.
    let again = store.new_job(run, id, JobKind::Review).unwrap();
    let refused = router
        .start_routed(&again.key, &spec, Some(false))
        .unwrap_err();
    assert!(
        matches!(refused, PortError::RateLimited { .. }),
        "{refused}"
    );
    assert!(!store.to_review_worker(&again.key).unwrap());
    assert_eq!(lanes.started().len(), 2);
    assert_eq!(
        router.recorded_by(JobKind::Review).as_deref(),
        Some(REVIEW_WORKER)
    );
    // The review started before trust stays where it runs: the pass finds
    // it on the lane runner, and it is not the review worker's.
    assert!(router.find(&before.key).unwrap().is_some());
    // A review started now is the review worker's, which has not connected.
    let after = store.new_job(run, id, JobKind::Review).unwrap();
    let down = router.start(&after.key, &spec).unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
    assert_eq!(lanes.started().len(), 2);
    // Its row carrying a launch's nonce, its key is the review worker's:
    // found there, not on the lane runner.
    let head = crate::types::CommitSha("0123456789abcdef".to_string());
    store.order_review(&after.key, &head).unwrap();
    let down = router.find(&after.key).unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
}

/// Identities 6: once trust is on, a pass's review, behaviour and verify
/// jobs go to the review worker and are recorded as `worker:review`; every
/// other job goes to the ticket's host. With the review worker down, a
/// review start is a down host's, which the pass waits on. Connected, the
/// launch names the head to fetch and carries no lane token.
#[test]
fn once_trust_is_on_review_jobs_go_to_the_review_worker() {
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::remote::{Connection, ReviewRouter};
    use crate::store::REVIEW_WORKER;
    let dir = temp_dir("router");
    let lanes = FakeJobRunner::new();
    let mut config = yard_config(&dir.0, "127.0.0.1:1");
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let tokens = crate::ports::github::live::TokenCache::default();
    let policy = crate::cli::live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens)
        .unwrap()
        .jobs;
    let (store, _clock) = crate::store::testing::store();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let repo = store.ticket(ticket).unwrap().repo;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap();
    store.trust_reviews("admin").unwrap();
    let router = ReviewRouter {
        lanes: &lanes,
        review: RemoteJobRunner {
            workers: Arc::new(Workers::default()),
            host: REVIEW_WORKER.to_string(),
            lane_token: Arc::new(|_| Ok(Some("a-lane-token".to_string()))),
            policy,
            review: Some("example/widgets".to_string()),
            order_review: Some(Arc::new(|_, _| Ok("n0".to_string()))),
            send_mid_run: true,
        },
        store: &store,
    };
    let spec = |kind: JobKind| JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        head: Some(crate::types::CommitSha("0123456789abcdef".to_string())),
        builds: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind,
        worktree: dir.0.join("lane"),
        brief: "Add the widget.".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: Some(crate::ports::job_runner::LaneToken(
            "a-lane-token".to_string(),
        )),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        assert_eq!(router.recorded_by(kind).as_deref(), Some(REVIEW_WORKER));
    }
    for kind in [JobKind::Build, JobKind::Fix, JobKind::Check] {
        assert_eq!(router.recorded_by(kind), None);
    }
    router
        .start("t-1-build-1000-1", &spec(JobKind::Build))
        .unwrap();
    assert_eq!(lanes.started().len(), 1);
    let down = router
        .start("t-1-review-1000-2", &spec(JobKind::Review))
        .unwrap_err();
    assert!(
        matches!(&down, PortError::HostDown { host } if host == REVIEW_WORKER),
        "{down}"
    );
    assert_eq!(lanes.started().len(), 1);
    // The launch of a real job row, with no review worker connected, never
    // went out: no nonce, and no token for it.
    let mut real = spec(JobKind::Review);
    real.ticket = ticket;
    let down = router.start(&job.key, &real).unwrap_err();
    assert!(matches!(&down, PortError::HostDown { .. }), "{down}");
    assert!(!store.job_to_review_worker(job.id).unwrap());
    assert!(store.review_grant(&repo, Some(&job.key)).unwrap().is_err());

    // The review worker connects: its launch is the order it runs.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(REVIEW_WORKER, client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let (sent, launched) = std::sync::mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch {
                    id,
                    key,
                    order,
                    token,
                } => {
                    sent.send((order, token)).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                _ => continue,
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(router.review.workers.insert(connection));
    router
        .start("t-1-review-1000-3", &spec(JobKind::Review))
        .unwrap();
    let (order, token) = launched.recv().unwrap();
    assert_eq!(token, None);
    assert_eq!(order.token, None);
    assert_eq!(order.worktree, PathBuf::new());
    let review = order.review.unwrap();
    assert_eq!(review.repo, "example/widgets");
    assert_eq!(review.commit.0, "0123456789abcdef");
    assert_eq!(review.fetch_token, None);
    assert_eq!(review.nonce.as_deref(), Some("n0"));
    assert_eq!(lanes.started().len(), 1);
    // Sent now, the job is still not authorized: its send wrote nothing that
    // grants, and only the review worker's answer, read by yardd's handler
    // of its connection, writes a receipt.
    router.start(&job.key, &real).unwrap();
    launched.recv().unwrap();
    assert!(store.review_grant(&repo, Some(&job.key)).unwrap().is_err());
    assert_eq!(store.review_receipt(job.id).unwrap(), None);

    // Trust routes a kept workflow save through the actual review order; the
    // remote has only the base branch and no wip ref.
    let origin = dir.0.join("remote/example/widgets");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "-b", "main"]);
    let commit = |repo: &Path, message: &str| {
        git(
            repo,
            &[
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=yard-test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        head_of(repo)
    };
    commit(&origin, "base");
    let clone = config.clones.join("example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        &dir.0,
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let head = commit(&clone, "kept workflow");
    git(
        &clone,
        &[
            "update-ref",
            &format!("refs/yard/kept/yard/{ticket}"),
            &head,
        ],
    );
    let mut kept = spec(JobKind::Review);
    kept.ticket = ticket;
    kept.head = Some(crate::types::CommitSha(head.clone()));
    kept.lane.head_kept = true;
    router.start("t-1-review-1000-4", &kept).unwrap();
    let (order, _) = launched.recv().unwrap();
    let mut worker = worker_config(&dir.0, "127.0.0.1:1", RIGHT);
    worker.review = true;
    worker.remote = Some(dir.0.join("remote").display().to_string());
    let checkout = runner::Runner::new(worker)
        .review_checkout(&order, order.review.as_ref().unwrap())
        .unwrap();
    assert_eq!(head_of(&checkout.worktree), head);
}

/// A host whose `capacity` refuses a harness is offered no job on it:
/// the pick passes its entries over, and a start sends no launch.
#[test]
fn a_host_refusing_a_harness_is_offered_none_of_its_jobs() {
    use crate::config::Harness;
    use crate::ports::job_runner::live::Model;
    use crate::ports::job_runner::remote::Connection;
    use crate::ports::job_runner::{JobKind, JobSpec};
    use std::sync::mpsc;

    let dir = temp_dir("refuse-harness");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", client.try_clone().unwrap()));
    let receiving = connection.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(client);
        while let Ok(Some(message)) = read(&mut reader) {
            receiving.receive(message);
        }
    });
    let (launches, launched) = mpsc::channel();
    let mut replies = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server);
        while let Ok(Some(message)) = read(&mut reader) {
            let reply = match message {
                Message::Find { id, .. } => Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                },
                Message::Launch { id, key, .. } => {
                    launches.send(key.clone()).unwrap();
                    Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    }
                }
                other => panic!("{other:?}"),
            };
            replies.write_all(reply.line().as_bytes()).unwrap();
        }
    });
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: vec!["claude".to_string()],
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    let workers = Arc::new(Workers::default());
    assert!(workers.insert(connection));
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT).live();
    config.state = dir.join("yardd-jobs");
    config.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into();
    let model = Model {
        harness: None,
        model: "example/builder".to_string(),
        effort: None,
        family: "example".to_string(),
        provider: "model:example/builder".to_string(),
        quota_key: None,
        equal: false,
    };
    config
        .models
        .insert((JobKind::Build, Tier::Normal), vec![model]);
    config.harness.table.insert(
        "claude".to_string(),
        Harness {
            program: "claude".to_string(),
            models: vec!["example/".to_string()],
            carries_env: true,
            cache_ttl_minutes: None,
        },
    );
    let runner = RemoteJobRunner {
        lane_token: no_lane_token(),
        workers,
        host: "lane-host".to_string(),
        policy: LiveJobRunner::new(config),
        review: None,
        order_review: None,
        send_mid_run: true,
    };
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: TicketId(1),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Build,
        worktree: dir.join("worktrees/t-1"),
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert_eq!(pick.skipped[0].1, "this host refuses harness claude");
    let error = runner.start("t-1-build-1-1", &spec).unwrap_err();
    assert!(
        error.to_string().contains("refuses harness claude"),
        "{error}"
    );
    assert!(launched.recv_timeout(Duration::from_millis(200)).is_err());
    let _ = fs::remove_dir_all(&dir);
}

/// `refuse_harness` is read from worker.toml and reaches the runner.
#[test]
fn refuse_harness_reaches_the_runner() {
    let dir = temp_dir("refuse-config");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    assert!(config.live().harness.refuse.is_empty());
    config.refuse_harness = vec!["claude".to_string()];
    assert_eq!(config.live().harness.refuse, ["claude"]);
    let _ = fs::remove_dir_all(&dir);
}
