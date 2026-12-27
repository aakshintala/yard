//! End-to-end helper output transfer through the worker connection.

use super::*;
use crate::ports::git::Git;
use crate::ports::job_runner::ActivationJob;
use crate::ports::job_runner::live::outputs::{Manifest, OutputLimits};

#[test]
fn helper_png_transfers_byte_for_byte_and_oversize_is_skipped() {
    let harness = format!(
        r##"#!/bin/sh
if [ -z "$YARD_OUTPUT_DIR" ]; then
    printf '%s\n' '{{"type":"result","is_error":false,"session_id":"s","result":"done"}}'
    exit 0
fi
printf '\211PNG\r\n\032\n\000\377' > "$YARD_OUTPUT_DIR/image.png"
dd if=/dev/zero of="$YARD_OUTPUT_DIR/large" bs=1048577 count=1 2>/dev/null
printf 'ok' > "$YARD_OUTPUT_DIR/outputs.json"
printf 'dot' > "$YARD_OUTPUT_DIR/.a.{}.tmp"
printf 'a' > "$YARD_OUTPUT_DIR/a"
long=$(printf '%0250d' 0)
printf 'long' > "$YARD_OUTPUT_DIR/$long"
printf '%s\n' '{{"type":"result","is_error":false,"session_id":"s","result":"done"}}'
"##,
        std::process::id()
    );
    let lane = Lane::open("output-transfer", "true", &harness, false);
    let worktree = lane.git.worktree("example/widgets", lane.ticket).unwrap();
    let mut spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Helper,
        worktree: worktree.path,
        brief: "write outputs".into(),
        revision: 0,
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
        activation: Some(ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            id: 9,
            model: "model-a".into(),
            timeout_ms: 60_000,
            token: String::new(),
            compact_window_tokens: 0,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
            outputs: Some(OutputLimits {
                files: 8,
                mb: 1,
                total_mb: 2,
            }),
        }),
        token: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let key = "t-0-helper-1000-1";
    let job = lane.jobs.start(key, &spec).unwrap();
    assert_eq!(
        lane.jobs.wait_for(&job, Duration::from_secs(60)).unwrap(),
        Some(JobState::Succeeded)
    );
    lane.jobs.result(&job).unwrap();
    let outputs = lane.config.jobs.state.join(key).join("outputs");
    assert_eq!(
        fs::read(outputs.join("files/image.png")).unwrap(),
        b"\x89PNG\r\n\x1a\n\x00\xff"
    );
    assert_eq!(fs::read(outputs.join("files/outputs.json")).unwrap(), b"ok");
    assert_eq!(
        fs::read(
            outputs
                .join("files")
                .join(format!(".a.{}.tmp", std::process::id()))
        )
        .unwrap(),
        b"dot"
    );
    assert_eq!(fs::read(outputs.join("files/a")).unwrap(), b"a");
    assert_eq!(
        fs::read(outputs.join("files").join("0".repeat(250))).unwrap(),
        b"long"
    );
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(outputs.join("outputs.json")).unwrap()).unwrap();
    assert!(
        manifest
            .skipped
            .iter()
            .any(|item| item.name == "large" && item.reason == "over file size")
    );
    assert!(!outputs.join("files/large").exists());
    let connection = lane.shared.workers.get("lane-host").unwrap();
    let planted_key = "t-0-helper-1000-42";
    spec.activation.as_mut().unwrap().outputs = None;
    let planted_job = lane.jobs.start(planted_key, &spec).unwrap();
    assert_eq!(
        lane.jobs
            .wait_for(&planted_job, Duration::from_secs(60))
            .unwrap(),
        Some(JobState::Succeeded)
    );
    let planted = lane.state.join(planted_key);
    fs::create_dir_all(planted.join("out")).unwrap();
    fs::write(planted.join("out/secret"), b"secret").unwrap();
    fs::write(
        planted.join("output-manifest.json"),
        r#"{"kept":[{"name":"secret","size":6}],"skipped":[]}"#,
    )
    .unwrap();
    let reply = connection
        .call(|id| Message::Result {
            id,
            key: planted_key.into(),
        })
        .unwrap();
    let Message::Reply { ok, .. } = reply else {
        panic!("unexpected result");
    };
    let ended: protocol::Ended = serde_json::from_value(ok).unwrap();
    assert!(ended.manifest.is_none());
    lane.jobs.result(&planted_job).unwrap();
    assert!(
        !lane
            .config
            .jobs
            .state
            .join(planted_key)
            .join("outputs")
            .exists()
    );
    assert!(
        connection
            .call(|id| Message::Fetch {
                id,
                key: planted_key.into(),
                file: None,
                output: Some("secret".into()),
                offset: 0,
                max: 100
            })
            .is_err()
    );
    for (file, output) in [
        (None, Some("missing")),
        (None, Some("large")),
        (Some("text"), Some("image.png")),
        (None, None),
    ] {
        let answer = connection.call(|id| Message::Fetch {
            id,
            key: key.into(),
            file: file.map(str::to_owned),
            output: output.map(str::to_owned),
            offset: 0,
            max: 100,
        });
        assert!(answer.is_err(), "fetch should be refused: {answer:?}");
    }
}
