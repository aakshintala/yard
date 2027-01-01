/// A sensitive handoff can cross the worker protocol without appearing in debug logs.
#[test]
fn handoff_form_round_trips_but_debug_hides_its_content() {
    let secret = "unredacted-job-secret";
    let message = Message::ScrubHandoff {
        id: 1,
        key: "job".into(),
        form: HandoffForm(secret.into()),
    };
    assert!(!format!("{message:?}").contains(secret));
    let encoded = serde_json::to_string(&message).unwrap();
    assert_eq!(serde_json::from_str::<Message>(&encoded).unwrap(), message);
}

/// A register over any number of ended dirs stays under the budget and
/// keeps every unfinished one.
#[test]
fn bounded_jobs_keeps_unfinished_and_newest_ended() {
    let entry = |n: usize, state| JobEntry {
        key: format!("job-directory-key-{n:08}"),
        state,
        tools: None,
    };
    let mut jobs: Vec<JobEntry> = (0..5000).map(|n| entry(n, JobDirState::Ended)).collect();
    jobs.push(entry(0, JobDirState::Running));
    let bounded = bounded_jobs(jobs, 64 * 1024);
    let bytes: usize = bounded
        .iter()
        .map(|job| serde_json::to_string(job).unwrap().len() + 1)
        .sum();
    assert!(bytes <= 64 * 1024, "{bytes}");
    assert!(bounded.iter().any(|j| j.state == JobDirState::Running));
    assert!(bounded.iter().any(|j| j.key.ends_with("00004999")));
    assert!(bounded.len() < 5000);
}

#[test]
fn edit_job_git_round_trips_without_a_ticket() {
    for call in [
        JobGitCall::Path {
            repo: "example/widgets".into(),
        },
        JobGitCall::Worktree {
            repo: "example/widgets".into(),
            base: "main".into(),
        },
        JobGitCall::Push {
            repo: "example/widgets".into(),
            base: "main".into(),
            message: "Edit".into(),
        },
        JobGitCall::Gate {
            repo: "example/widgets".into(),
            command: "cargo test".into(),
            timeout_secs: 60,
        },
        JobGitCall::Remove {
            repo: "example/widgets".into(),
        },
    ] {
        let message = Message::JobGit {
            id: 7,
            job: 42,
            base_branch: "main".into(),
            call,
            token: None,
        };
        let line = message.line();
        assert!(!line.contains("ticket"));
        let decoded: Message = serde_json::from_str(&line).unwrap();
        assert_eq!(decoded, message);
        assert_eq!(decoded.with_id(9).id(), Some(9));
    }
}

use super::*;
use crate::ports::PortError;
use crate::ports::git::Worktree;
use crate::ports::job_runner::LaneToken;
use crate::ports::job_runner::live::CheckOrder;
use crate::types::{CommitSha, TicketId};
use crate::update_helper::{Answer, OrderKind, UpdateOrder};

/// The version names the commit built, or the sources when there is no git
/// checkout: 12 hex digits either way, so two builds of different code are
/// refused to each other (D24).
#[test]
fn the_version_names_the_commit_built() {
    let commit = VERSION
        .strip_prefix(concat!(env!("CARGO_PKG_VERSION"), "+"))
        .unwrap_or_else(|| panic!("{VERSION} names no commit"));
    assert_eq!(commit.len(), 12, "{VERSION}");
    assert!(commit.bytes().all(|b| b.is_ascii_hexdigit()), "{VERSION}");
}

fn round_trip(message: Message, kind: &str) {
    let line = message.line();
    assert!(line.ends_with('\n') && !line.trim_end().contains('\n'));
    let value: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["type"], kind, "{line}");
    assert_eq!(serde_json::from_str::<Message>(&line).unwrap(), message);
}

fn ended() -> Ended {
    Ended {
        manifest: None,
        state: JobState::Failed,
        exit: "exit 1".to_string(),
        log: "stdout".to_string(),
        tokens: None,
        usage: Usage::default(),
        cut: false,
        output: JobOutput::Check {
            failed: vec!["a::b".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 1".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        },
        files: vec![JobFile {
            name: "stdout".to_string(),
            bytes: 12,
        }],
    }
}

#[test]
fn register_round_trips() {
    let jobs = vec![JobEntry {
        key: "t-1-build-1-1".to_string(),
        state: JobDirState::Running,
        tools: Some("abc-def".to_string()),
    }];
    let message = Message::Register {
        host: "box".to_string(),
        token: "secret".to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("/c"),
        worktrees: PathBuf::from("/w"),
        guards: Some(Vec::new()),
        update: Some(Answer {
            id: Some("deploy-3-2".to_string()),
            action: Some("previous".to_string()),
            commit: Some("c".repeat(40)),
            outcome: "refused".to_string(),
            reason: Some("bad config".to_string()),
            running: Some("d".repeat(40)),
            from: None,
            to: Some(7),
        }),
        jobs,
        pinned: true,
        tools: Some(ToolsAt {
            version: "abc-def".to_string(),
            n: 3,
        }),
        scope: Default::default(),
    };
    round_trip(message, "register");
}

/// A worker from before the guards were reported sends none: that is not
/// a worker that runs no guard.
#[test]
fn a_register_with_no_guards_is_one_whose_guards_are_unknown() {
    let line = r#"{"type":"register","host":"box","token":"t","version":"1","clones":"/c","worktrees":"/w","pinned":false,"jobs":[]}"#;
    let Message::Register { guards, .. } = serde_json::from_str(line).unwrap() else {
        panic!("not a register");
    };
    assert_eq!(guards, None);
}

#[test]
fn tools_messages_round_trip() {
    let sha = "a".repeat(40);
    let repo = "o/tools".to_string();
    let forbid = vec!["/home/".to_string()];
    round_trip(
        Message::Tools {
            sha: sha.clone(),
            n: 2,
            repo: repo.clone(),
            forbid,
        },
        "tools",
    );
    let version = "aaa-bbb".to_string();
    round_trip(Message::ToolsOk { n: 2, version }, "tools_ok");
    let reason = "no such commit".to_string();
    round_trip(
        Message::ToolsFailed {
            n: 2,
            sha: sha.clone(),
            reason,
        },
        "tools_failed",
    );
    let github_token = Some(crate::ports::job_runner::LaneToken(
        "worker-secret".to_string(),
    ));
    let tree = Message::ToolsTree {
        id: 4,
        repo,
        sha,
        github_token,
    };
    assert!(!format!("{tree:?}").contains("worker-secret"));
    assert_eq!(tree.id(), Some(4));
    round_trip(tree, "tools_tree");
    let clone = Message::CloneRepo {
        id: 4,
        repo: "example/widgets".to_string(),
        github_token: Some(crate::ports::job_runner::LaneToken(
            "worker-secret".to_string(),
        )),
    };
    assert!(!format!("{clone:?}").contains("worker-secret"));
    round_trip(clone, "clone_repo");
    let repo = "example/widgets".to_string();
    round_trip(Message::RemoveClone { id: 4, repo }, "remove_clone");
    let key = "t-1-build-1-1".to_string();
    let fail = Message::Fail {
        id: 7,
        key: key.clone(),
        note: "tools version x is gone".to_string(),
    };
    assert_eq!(fail.id(), Some(7));
    round_trip(fail, "fail");
    let retool = Message::Retool {
        id: 5,
        key,
        to: None,
    };
    assert_eq!(retool.clone().with_id(6).id(), Some(6));
    round_trip(retool, "retool");
}

#[test]
fn registered_round_trips() {
    let stop = vec!["t-2-fix-1-3".to_string()];
    round_trip(
        Message::Registered {
            lease_secs: 7200,
            stop: stop.clone(),
            token_expires_at: None,
        },
        "registered",
    );
    round_trip(
        Message::Registered {
            lease_secs: 7200,
            stop,
            token_expires_at: Some(1_700_000_000_000),
        },
        "registered",
    );
}

#[test]
fn refused_round_trips() {
    let reason = "wrong token".to_string();
    let order = |action, token: Option<&str>| UpdateOrder {
        id: "deploy-4-2".to_string(),
        action,
        commit: "2".repeat(40),
        token: token.map(|token| LaneToken(token.to_string())),
        review_left_out: false,
    };
    let update = Some(order(OrderKind::Previous, Some("ghs_x")));
    let refused = Message::Refused {
        reason: reason.clone(),
        update,
    };
    round_trip(refused, "refused");
    let refused = Message::Refused {
        reason,
        update: None,
    };
    // As a yardd from before the order sends it.
    let line = r#"{"type":"refused","reason":"wrong token"}"#;
    assert_eq!(refused.line().trim_end(), line);
    assert_eq!(serde_json::from_str::<Message>(line).unwrap(), refused);
    round_trip(
        Message::Update {
            id: 9,
            order: order(OrderKind::Fetch, None),
        },
        "update",
    );
}

#[test]
fn launch_round_trips() {
    let order = Order {
        warm_up: false,
        outputs: None,
        check_log: None,
        edit: false,
        kind: JobKind::Check,
        ticket: Some(TicketId(1)),
        worktree: PathBuf::from("/w/t-1"),
        findings: vec![3],
        prompt: None,
        model: None,
        check: Some(CheckOrder {
            first: None,
            builds: None,
            build_threads: None,
            split: None,
            check: "cargo test".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            check_timeout_ms: 1000,
            check_env: vec!["CI".to_string()],
            base_timeout_ms: None,
            failed_test_pattern: None,
            passed_test_pattern: None,
            cache_max_gb: None,
            running_test_pattern: None,
            test_report: None,
            phase: None,
            failed_first: Vec::new(),
            compare_base: false,
        }),
        job_timeout_ms: None,
        resume: None,
        env: Vec::new(),
        thread_env: Vec::new(),
        start_within_secs: Some(60),
        harness: None,
        format: None,
        token: Some(crate::ports::job_runner::LaneToken(
            "yard_lane_x".to_string(),
        )),
        tools: Some(crate::ports::job_runner::live::OrderTools {
            dir: PathBuf::from("/tools/abc-def"),
            skills: vec!["SKILLS".to_string()],
        }),
        pin_tools: true,
        review: None,
        restore: None,
        compact_window_tokens: None,
        session_keep_days: None,
        slot: None,
        head: None,
        ending: None,
        every_job: None,
        system: None,
        role_tools: None,
        auto_mode_settings: None,
        owner_messages: Vec::new(),
        token_limit: None,
        measure_build: false,
        resume_session: None,
        policy: None,
    };
    assert!(
        serde_json::to_value(&order)
            .unwrap()
            .get("outputs")
            .is_none()
    );
    let mut helper = order.clone();
    helper.kind = JobKind::Helper;
    helper.check = None;
    helper.outputs = Some(crate::ports::job_runner::OutputLimits {
        files: 40,
        mb: 4,
        total_mb: 32,
    });
    assert_eq!(
        serde_json::to_value(&helper).unwrap()["outputs"],
        serde_json::json!({"files": 40, "mb": 4, "total_mb": 32})
    );
    round_trip(
        Message::Launch {
            id: 2,
            key: "t-0-helper-1-1".into(),
            order: Box::new(helper),
            token: None,
        },
        "launch",
    );
    let key = "t-1-check-1-1".to_string();
    let token = Some("yard_lane_x".to_string());
    round_trip(
        Message::Launch {
            id: 1,
            key,
            order: Box::new(order),
            token,
        },
        "launch",
    );
}

#[test]
fn started_round_trips() {
    let (key, handle) = ("t-1-build-1-1".to_string(), "t-1-build-1-1".to_string());
    let tools = Some(JobTools {
        version: "abc-def".to_string(),
        unpinned: vec!["plain".to_string()],
    });
    round_trip(
        Message::Started {
            id: 2,
            key,
            handle,
            tools,
            nonce: Some("00ff".to_string()),
            head: Some("c1".to_string()),
        },
        "started",
    );
}

#[test]
fn session_log_messages_round_trip() {
    let events = vec![serde_json::json!({"kind": "said", "at": 1, "text": "hi"})];
    round_trip(
        Message::LogAppend {
            job: "t-1-build-1-1".to_string(),
            from: 3,
            events,
        },
        "log.append",
    );
    round_trip(
        Message::LogNext {
            job: "t-1-build-1-1".to_string(),
            next: 4,
            closed: false,
            refused: false,
        },
        "log.next",
    );
    round_trip(
        Message::LogNext {
            job: "t-1-build-1-1".to_string(),
            next: 4,
            closed: true,
            refused: false,
        },
        "log.next",
    );
    round_trip(
        Message::Remove {
            id: 3,
            key: "t-1-build-1-1".to_string(),
        },
        "remove",
    );
    round_trip(
        Message::Events {
            id: 2,
            key: "t-1-build-1-1".to_string(),
            from: 0,
            max: 10,
        },
        "events",
    );
}

#[test]
fn find_round_trips() {
    let key = "t-1-build-1-1".to_string();
    round_trip(Message::Find { id: 3, key }, "find");
}

#[test]
fn result_round_trips() {
    let key = "t-1-build-1-1".to_string();
    round_trip(Message::Result { id: 4, key }, "result");
    let ok = serde_json::to_value(ended()).unwrap();
    round_trip(Message::Reply { id: 4, ok }, "reply");
}

#[test]
fn send_round_trips() {
    round_trip(
        Message::Send {
            id: 9,
            key: "t-1-build-1-1".to_string(),
            text: "[yard] decision".to_string(),
        },
        "send",
    );
}

#[test]
fn test_calls_round_trip() {
    let key = "t-1-check-1-1".to_string();
    for call in [
        TestCall::Awaits,
        TestCall::SlotOf,
        TestCall::Start {
            slot: 2,
            threads: Some(4),
        },
        TestCall::NeedsToken,
        TestCall::GiveToken {
            token: LaneToken("a-token".to_string()),
        },
    ] {
        let key = key.clone();
        round_trip(Message::Test { id: 5, key, call }, "test");
    }
}

#[test]
fn tokens_round_trips() {
    let key = "t-0-activation-1-1".to_string();
    round_trip(
        Message::Session {
            id: 8,
            key: key.clone(),
            ended: true,
        },
        "session",
    );
    round_trip(Message::Tokens { id: 8, key }, "tokens");
}

#[test]
fn older_finished_without_manifest_still_decodes() {
    let mut value = serde_json::to_value(ended()).unwrap();
    value.as_object_mut().unwrap().remove("manifest");
    let decoded: Ended = serde_json::from_value(value).unwrap();
    assert!(decoded.manifest.is_none());
}

#[test]
fn fetch_round_trips() {
    let (key, file) = ("t-1-check-1-1".to_string(), "base/stdout".to_string());
    let message = Message::Fetch {
        id: 6,
        key,
        file: Some(file),
        output: None,
        offset: 3,
        max: 1024,
    };
    round_trip(message, "fetch");
    let fetched = Fetched {
        data: "aGk=".to_string(),
        eof: true,
    };
    let ok = serde_json::to_value(fetched).unwrap();
    round_trip(Message::Reply { id: 6, ok }, "reply");
}

#[test]
fn cancel_round_trips() {
    let key = "t-1-review-behaviour-1-1".to_string();
    let kind = JobKind::Behaviour;
    round_trip(Message::Cancel { id: 5, key, kind }, "cancel");
    let error = CallError::from_port(&PortError::Failed {
        port: "job_runner",
        message: "no".to_string(),
    });
    round_trip(Message::Error { id: 5, error }, "error");
}

#[test]
fn finished_round_trips() {
    let key = "t-1-check-1-1".to_string();
    let message = Message::Finished {
        key,
        ended: ended(),
    };
    let value = serde_json::to_value(&message).unwrap();
    assert_eq!(value["log"], "stdout");
    assert_eq!(value["files"][0]["bytes"], 12);
    assert_eq!(value["output"]["type"], "check");
    round_trip(message, "finished");
}

#[test]
fn jobs_and_ended_round_trip_and_a_reply_takes_a_new_id() {
    round_trip(Message::Jobs { id: 3 }, "jobs");
    round_trip(Message::Repos { id: 4 }, "repos");
    round_trip(
        Message::Cargo {
            id: 5,
            repos: vec!["o/r".to_string()],
        },
        "cargo",
    );
    round_trip(
        Message::Cache {
            id: 5,
            call: CacheCall::Clear {
                repo: "o/r".to_string(),
            },
        },
        "cache",
    );
    round_trip(
        Message::Cache {
            id: 6,
            call: CacheCall::SlotDirs,
        },
        "cache",
    );
    round_trip(
        Message::Cache {
            id: 7,
            call: CacheCall::Guards,
        },
        "cache",
    );
    round_trip(
        Message::Cache {
            id: 7,
            call: CacheCall::Settle,
        },
        "cache",
    );
    round_trip(
        Message::Cache {
            id: 8,
            call: CacheCall::Sweep {
                caps: std::collections::BTreeMap::from([("o/r".to_string(), 20)]),
                held: vec![("o/r".to_string(), 1)],
            },
        },
        "cache",
    );
    round_trip(
        Message::Cache {
            id: 8,
            call: CacheCall::Expire {
                repo: "o/r".to_string(),
                slot: 2,
                group: Some(4242),
                job: "t-1-build-1".to_string(),
                started_ms: Some(1_000),
            },
        },
        "cache",
    );
    let key = "t-1-check-1-1".to_string();
    let message = Message::Ended {
        key,
        ended: ended(),
    };
    assert_eq!(serde_json::to_value(&message).unwrap()["log"], "stdout");
    round_trip(message, "ended");
    let reply = Message::Reply {
        id: 4,
        ok: serde_json::Value::Null,
    };
    assert_eq!(reply.id(), Some(4));
    assert_eq!(reply.with_id(9).id(), Some(9));
    assert_eq!(Message::Restart.with_id(9).id(), None);
}

#[test]
fn locate_round_trips() {
    let recorded = Worktree {
        path: PathBuf::from("/old/example/widgets/t-1"),
        branch: "yard/t-1".to_string(),
    };
    let call = GitCall::Locate {
        repo: "example/widgets".to_string(),
        recorded,
        branch: None,
        given_up: false,
        start: Some(crate::ports::git::Start::Commit(CommitSha("abc".into()))),
    };
    let message = Message::Git {
        id: 5,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call,
        token: None,
    };
    assert_eq!(serde_json::to_value(&message).unwrap()["op"], "locate");
    round_trip(message, "git");
}

#[test]
fn heartbeat_round_trips() {
    round_trip(
        Message::Heartbeat {
            seq: 7,
            running: 2,
            gauges: None,
            guards: None,
        },
        "heartbeat",
    );
    let gauges = crate::gauges::Gauges {
        disks: vec![crate::gauges::DiskGauge {
            path: "/w".to_string(),
            free_gb: 40,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: Some(crate::gauges::Memory {
            total_mb: 30_000,
            avail_mb: 6_000,
        }),
        mem_pressure: Some(3),
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    };
    round_trip(
        Message::Heartbeat {
            seq: 8,
            running: 0,
            gauges: Some(gauges),
            guards: Some(vec!["t-1-build-1~slot".to_string()]),
        },
        "heartbeat",
    );
}

#[test]
fn capacity_round_trips() {
    let message = Message::Capacity {
        lanes: Some(2),
        builds: None,
        jobs: Some(1),
        repos: vec!["owner/name".to_string()],
        only_marked: true,
        refuse_harness: vec!["claude".to_string()],
        check_env: vec!["CARGO_BUILD_JOBS=2".to_string()],
        test_threads: Some(4),
        os: Some("mac".to_string()),
        split: false,
    };
    round_trip(message, "capacity");
}

#[test]
fn heartbeat_ack_round_trips() {
    round_trip(
        Message::HeartbeatAck {
            seq: 7,
            token_expires_at: None,
        },
        "heartbeat_ack",
    );
    round_trip(
        Message::HeartbeatAck {
            seq: 8,
            token_expires_at: Some(1_700_000_000_000),
        },
        "heartbeat_ack",
    );
}

#[test]
fn git_round_trips_with_op_and_args() {
    let worktree = Worktree {
        path: PathBuf::from("/w/example/widgets/t-1"),
        branch: "yard/t-1".to_string(),
    };
    let message = Message::Git {
        id: 8,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call: GitCall::IsAncestor {
            worktree,
            ancestor: CommitSha("a".to_string()),
            descendant: CommitSha("b".to_string()),
        },
        token: None,
    };
    let value = serde_json::to_value(&message).unwrap();
    assert_eq!(value["op"], "is_ancestor", "{value}");
    assert_eq!(value["ticket"], "t-1", "{value}");
    assert_eq!(value["args"]["ancestor"], "a", "{value}");
    round_trip(message, "git");
    let call = GitCall::RemoveWorktree {
        repo: "example/widgets".to_string(),
    };
    let message = Message::Git {
        id: 9,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call,
        token: Some("yard_lane_x".to_string()),
    };
    round_trip(message, "git");
}

#[test]
fn every_port_error_kind_survives_the_trip() {
    let port = "git";
    let message = "the head is c".to_string();
    let errors = [
        PortError::Failed {
            port,
            message: message.clone(),
        },
        PortError::HeadMoved {
            port,
            message: message.clone(),
        },
        PortError::NotMergeable {
            port,
            message: message.clone(),
        },
        PortError::RateLimited {
            port,
            wait: std::time::Duration::from_secs(30),
            message: message.clone(),
            held_by: crate::ports::HeldBy::Port,
        },
        PortError::BranchMissing {
            port,
            message: message.clone(),
        },
        PortError::MergeBlocked {
            port,
            message: message.clone(),
        },
        PortError::WorkflowRefused {
            port,
            message: message.clone(),
        },
        PortError::Unknown {
            port,
            message: message.clone(),
        },
    ];
    for error in errors {
        let call = CallError::from_port(&error);
        let line = Message::Error { id: 1, error: call }.line();
        let Message::Error { error: back, .. } = serde_json::from_str(&line).unwrap() else {
            panic!("{line}");
        };
        assert_eq!(back.into_port(port), error, "{line}");
    }
}
