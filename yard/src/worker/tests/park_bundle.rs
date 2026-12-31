//! `yard park bundle` (parks.md section 3b): the taker of a `workflow_edit`
//! park gets the park's commit as a bundle the runner on the ticket's host
//! writes, whether the park holds a push or a close, by the socket's path or
//! over the network API.

use crate::StoreConfig;
use std::time::Duration;

use super::*;
use crate::ports::git::Git;
use crate::service::LiveLanes;
use crate::service::actor::{self, Actor};
use crate::service::tokens::LaneTokens;
use crate::types::{CommitSha, Timestamp};

const REPO: &str = "example/widgets";

/// A lane whose worktree, on the worker's host, holds a commit that edits
/// a workflow and was pushed nowhere, parked `workflow_edit` at `step`.
/// Returns yardd's lanes over that worker, a store routed by the config
/// (so the park goes to switchyard, which holds `workflows`), and the
/// commit.
fn parked(name: &str, step: &str) -> (Lane, LiveLanes, Store, CommitSha) {
    parked_with(name, step, |_| {})
}

/// [`parked`], with `add` writing more into the worktree, at the path it
/// is given, before the commit.
fn parked_with(
    name: &str,
    step: &str,
    add: impl FnOnce(&Path),
) -> (Lane, LiveLanes, Store, CommitSha) {
    let lane = Lane::new(name, "true");
    let store = Store::open_configured(&lane.config, Arc::new(SystemClock)).unwrap();
    let worktree = lane.git.worktree(REPO, lane.ticket).unwrap();
    add(&worktree.path);
    let workflow = worktree.path.join(".github/workflows/ci.yml");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    fs::write(&workflow, "on: push\n").unwrap();
    let commit = lane.git.commit(&worktree, "Edit the workflow").unwrap();
    let branch = format!("yard/{}", lane.ticket);
    if step == "push" {
        let held = serde_json::json!({
            "commit": commit,
            "branch": branch,
            "paths": [".github/workflows/ci.yml"],
            "permissions": [],
            "question": null,
        });
        store
            .append_event(lane.ticket, crate::store::PUSH_HELD, &held)
            .unwrap();
    }
    if step == "after_merge" {
        // As the close does: an untracked file, and the commit it would
        // save recorded when it parks.
        fs::write(worktree.path.join("notes.txt"), "not committed\n").unwrap();
        let saved = lane
            .git
            .closed_workflows(REPO, lane.ticket)
            .unwrap()
            .unwrap();
        let held = serde_json::json!({
            "commit": saved.commit,
            "reference": format!("refs/yard/closed/{}", lane.ticket),
            "paths": [".github/workflows/ci.yml"],
        });
        store
            .append_event(lane.ticket, crate::store::CLOSE_HELD, &held)
            .unwrap();
    }
    let park = serde_json::json!({
        "step": step,
        "reason": "workflow_edit",
        "seen": "the push edits .github/workflows/ci.yml",
        "logs": [],
    });
    store.append_event(lane.ticket, "parked", &park).unwrap();
    assert_eq!(
        store.open_park(lane.ticket).unwrap().unwrap().addressee,
        "switchyard"
    );
    let lanes = LiveLanes {
        config: crate::config::Live::from(lane.config.clone()),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    (lane, lanes, store, commit)
}

fn switchyard() -> Actor {
    Actor::Identity("role:switchyard".to_string())
}

/// What a fresh clone of the remote gets from the bundle at `out`: `git
/// bundle verify` passes there, and the commit its one ref names.
fn fetched(lane: &Lane, out: &Path, ticket: TicketId) -> (PathBuf, String) {
    let fresh = lane.dir.join("fresh");
    git(
        &lane.dir,
        &["clone", "--quiet", "remote.git", fresh.to_str().unwrap()],
    );
    git(
        &fresh,
        &["bundle", "verify", "--quiet", out.to_str().unwrap()],
    );
    let heads = git_out(&fresh, &["bundle", "list-heads", out.to_str().unwrap()]);
    assert_eq!(heads.lines().count(), 1, "one ref: {heads}");
    let one = format!("refs/yard/bundle/{ticket}");
    assert!(heads.ends_with(&one), "{heads}");
    git(
        &fresh,
        &[
            "fetch",
            "--quiet",
            out.to_str().unwrap(),
            &format!("{one}:refs/heads/got"),
        ],
    );
    let got = git_out(&fresh, &["rev-parse", "refs/heads/got"]);
    (fresh, got)
}

/// The worker's clone holds no ref of yard's after the bundle: the runner
/// wrote none that stayed.
fn no_yard_refs(lane: &Lane) {
    let clone = lane.dir.join("worker/clones/example/widgets");
    assert_eq!(git_out(&clone, &["for-each-ref", "refs/yard"]), "");
}

#[test]
fn the_taker_of_a_held_push_gets_its_head_as_a_bundle_and_the_event_names_it() {
    let (lane, lanes, store, commit) = parked("bundle-push", "push");
    let ticket = lane.ticket;
    let output =
        crate::service::server::park_bundle(&store, &lanes, ticket, &switchyard()).unwrap();
    let out = lane.dir.join("t.bundle");
    let output = crate::cli::write_bundle(output, &out).unwrap();
    assert_eq!(output.value["commit"], commit.0);
    assert_eq!(output.value["ref"], format!("refs/heads/yard/{ticket}"));
    assert!(output.value.get("bundle").is_none(), "{}", output.value);
    assert!(output.text.starts_with(&commit.0), "{}", output.text);

    // No remote ref holds the commit; the bundle carries it.
    assert!(!on_remote(&lane.dir, &format!("refs/heads/yard/{ticket}")));
    let (_, got) = fetched(&lane, &out, ticket);
    assert_eq!(got, commit.0);
    no_yard_refs(&lane);

    let events = store.events(ticket).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, crate::store::PARK_BUNDLED);
    assert_eq!(last.payload["commit"], commit.0);
    assert_eq!(last.payload["by"], "switchyard");
    // The park stands.
    assert!(store.parked(ticket).unwrap());
}

#[test]
fn a_close_park_bundles_what_the_close_saves_untracked_files_included() {
    let (lane, lanes, store, head) = parked("bundle-close", "after_merge");
    let ticket = lane.ticket;
    let worktree = lane.git.worktree(REPO, ticket).unwrap();
    let recorded = store
        .events(ticket)
        .unwrap()
        .iter()
        .find(|event| event.name == crate::store::CLOSE_HELD)
        .unwrap()
        .payload["commit"]
        .as_str()
        .unwrap()
        .to_string();
    // The worktree changes while parked: the taker still gets the commit
    // the park holds.
    fs::write(worktree.path.join("notes.txt"), "changed while parked\n").unwrap();
    fs::write(worktree.path.join("more.txt"), "new\n").unwrap();
    let output =
        crate::service::server::park_bundle(&store, &lanes, ticket, &switchyard()).unwrap();
    let out = lane.dir.join("closed.bundle");
    let output = crate::cli::write_bundle(output, &out).unwrap();
    assert_eq!(output.value["ref"], format!("refs/yard/closed/{ticket}"));
    let (fresh, got) = fetched(&lane, &out, ticket);
    assert_eq!(output.value["commit"], got);
    assert_eq!(got, recorded);
    // The saved commit: the worktree's files on top of its head.
    assert_eq!(git_out(&fresh, &["rev-parse", &format!("{got}^")]), head.0);
    assert_eq!(
        git_out(&fresh, &["show", &format!("{got}:notes.txt")]),
        "not committed"
    );
    no_yard_refs(&lane);
    // The worktree is as it was: the file is still uncommitted.
    assert_eq!(
        git_out(&worktree.path, &["rev-parse", "HEAD"]),
        head.0,
        "the branch did not move"
    );
    let last = store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, crate::store::PARK_BUNDLED);
    assert_eq!(last.payload["commit"], got);
}

#[test]
fn a_caller_other_than_the_taker_is_refused_and_nothing_is_bundled() {
    let (lane, lanes, store, _) = parked("bundle-not-taker", "push");
    let ticket = lane.ticket;
    for caller in [
        Actor::Identity("role:flywheel".to_string()),
        Actor::Identity(format!("lane:{ticket}")),
    ] {
        let error = crate::service::server::park_bundle(&store, &lanes, ticket, &caller)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("the park's taker is switchyard"),
            "{caller:?}: {error}"
        );
    }
    assert!(
        store
            .events(ticket)
            .unwrap()
            .iter()
            .all(|event| event.name != crate::store::PARK_BUNDLED)
    );
}

/// While roles share `yardd`'s user their sessions reach the socket as
/// `admin`, so admin gets a role's park (D-419-1); the record names admin
/// and the taker.
#[test]
fn admin_bundles_a_park_whose_taker_is_a_role() {
    let (lane, lanes, store, commit) = parked("bundle-admin", "push");
    let ticket = lane.ticket;
    let output =
        crate::service::server::park_bundle(&store, &lanes, ticket, &Actor::Admin).unwrap();
    assert_eq!(output.value["commit"], commit.0);
    let last = store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, crate::store::PARK_BUNDLED);
    assert_eq!(last.payload["by"], "admin");
    assert_eq!(last.payload["taker"], "switchyard");
}

/// A role token bound to `uid`, as `yard token issue --bind-uid` makes one.
fn role_token(store: &Store, role: &str, token: &str, uid: u32) {
    let new = crate::store::NewToken {
        identity: format!("role:{role}"),
        hash: actor::hash(token),
        scope: serde_json::json!({}),
        bind_uid: Some(uid),
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.issue_token(&new, "admin").unwrap();
}

/// A request for `ticket`'s bundle over the socket, from `peer`, carrying `token`.
fn socket_bundle(
    lane: &Lane,
    ticket: TicketId,
    token: &str,
    peer: u32,
) -> crate::service::server::Response {
    let lanes = LiveLanes {
        config: crate::config::Live::from(lane.config.clone()),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let server = crate::service::server::Server {
        config: crate::config::Live::from(lane.config.clone()),
        clock: Arc::new(SystemClock),
        lanes: Arc::new(lanes),
        shared: lane.shared.clone(),
        request_timeout: Duration::from_secs(30),
        response_timeout: Duration::from_secs(30),
    };
    let out = lane.dir.join("socket.bundle");
    let argv = [
        "yard",
        "park",
        "bundle",
        &ticket.to_string(),
        "--out",
        out.to_str().unwrap(),
    ];
    let cli = crate::cli::Cli::try_parse_from(argv).unwrap();
    let mut request = crate::cli::request(&cli.command).unwrap();
    request.token = Some(token.to_string());
    server.answer_from(&request, peer)
}

/// A role's token, presented over the socket from the role's own uid, makes
/// the caller that role, not `admin` (D-419-1): another role's park is
/// refused and nothing is bundled; its own is bundled.
#[test]
fn a_role_token_that_is_not_the_takers_is_refused_over_the_socket() {
    use crate::service::server::Response;
    let (lane, _, store, commit) = parked("bundle-socket-role", "push");
    let ticket = lane.ticket;
    let (flywheel, taker) = (
        "yard_role_flywheelsocketbundletoken",
        "yard_role_takersocket",
    );
    let uid = actor::own_uid() + 1;
    role_token(&store, "flywheel", flywheel, uid);
    role_token(&store, "switchyard", taker, uid + 1);
    let refused = socket_bundle(&lane, ticket, flywheel, uid);
    let Response::Error(error) = refused else {
        panic!("a role that is not the taker was given the bundle");
    };
    assert!(
        error.contains("the park's taker is switchyard, not flywheel"),
        "{error}"
    );
    assert!(
        store
            .events(ticket)
            .unwrap()
            .iter()
            .all(|event| event.name != crate::store::PARK_BUNDLED)
    );
    let Response::Ok(output) = socket_bundle(&lane, ticket, taker, uid + 1) else {
        panic!("the taker was refused its bundle");
    };
    assert_eq!(output.value["commit"], commit.0);
}

/// Once the taker's role has a token bound to a uid of its own, `admin` is
/// refused its park again: the exemption lasts only while roles share
/// `yardd`'s uid (D-419-1).
#[test]
fn admin_is_refused_a_role_park_once_the_role_has_its_own_uid() {
    use crate::service::server::Response;
    let (lane, _, store, _) = parked("bundle-admin-ends", "push");
    let ticket = lane.ticket;
    role_token(
        &store,
        "switchyard",
        "yard_role_ownuidtoken",
        actor::own_uid() + 1,
    );
    let Response::Error(error) = socket_bundle(&lane, ticket, "", actor::own_uid()) else {
        panic!("admin was given a park whose taker has its own uid");
    };
    assert!(
        error.contains("the park's taker is switchyard, not admin"),
        "{error}"
    );
}

/// The network API: an activation of the taker asks for the bundle by URL,
/// and the bundle the worker's runner wrote on its host comes back in the
/// answer.
#[test]
fn a_remote_hosts_bundle_comes_back_over_the_network_api() {
    let (lane, lanes, store, commit) = parked("bundle-http", "push");
    let ticket = lane.ticket;
    let activation = crate::store::testing::running_activation(&store, "switchyard");
    let token = "yard_role_bundletokenforthenetworkapi";
    store
        .issue_activation_token(
            activation,
            "switchyard",
            &actor::hash(token),
            Timestamp(i64::MAX),
        )
        .unwrap();
    let listener = crate::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = crate::service::console::Console {
        config: crate::config::Live::from(lane.config.clone()),
        clock: Arc::new(SystemClock),
        shared: lane.shared.clone(),
        lanes: Arc::new(lanes),
        timeout: Duration::from_secs(30),
    };
    std::thread::spawn(move || console.serve(listener));

    let out = lane.dir.join("http.bundle");
    let argv = [
        "yard",
        "park",
        "bundle",
        &ticket.to_string(),
        "--out",
        out.to_str().unwrap(),
    ];
    let cli = crate::cli::Cli::try_parse_from(argv).unwrap();
    let mut request = crate::cli::request(&cli.command).unwrap();
    // yardd is told no path.
    assert!(
        !serde_json::to_string(&request.command)
            .unwrap()
            .contains(out.to_str().unwrap())
    );
    request.token = Some(token.to_string());
    let output = crate::service::server::ask_url(&format!("http://{addr}"), &request).unwrap();
    crate::cli::write_bundle(output, &out).unwrap();
    let (_, got) = fetched(&lane, &out, ticket);
    assert_eq!(got, commit.0);
    let last = store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.payload["by"], "switchyard");
}

/// The base branch holding the park's commit does not stop the bundle: a
/// taker's clone may not have it, so the bundle carries it whole.
#[test]
fn a_commit_already_on_the_base_branch_is_still_bundled() {
    let (lane, lanes, store, commit) = parked("bundle-on-base", "push");
    let ticket = lane.ticket;
    let worktree = lane.git.worktree(REPO, ticket).unwrap();
    git(
        &worktree.path,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&worktree.path, &["fetch", "--quiet", "origin"]);
    let output =
        crate::service::server::park_bundle(&store, &lanes, ticket, &switchyard()).unwrap();
    let out = lane.dir.join("onbase.bundle");
    crate::cli::write_bundle(output, &out).unwrap();
    let fresh = lane.dir.join("fresh-empty");
    git(&lane.dir, &["init", "--quiet", fresh.to_str().unwrap()]);
    git(
        &fresh,
        &["bundle", "verify", "--quiet", out.to_str().unwrap()],
    );
    let one = format!("refs/yard/bundle/{ticket}");
    git(
        &fresh,
        &[
            "fetch",
            "--quiet",
            out.to_str().unwrap(),
            &format!("{one}:refs/heads/got"),
        ],
    );
    assert_eq!(git_out(&fresh, &["rev-parse", "refs/heads/got"]), commit.0);
}

/// t-816: a remote job's build edits a workflow; GitHub refuses any push of
/// it from a token without `workflows`, to the wip ref too. The ticket parks
/// `workflow_edit` at the push, and its head must then be in yardd's own
/// clone as `refs/yard/parked/<branch>` (D-816-1), so an approved push needs
/// no access to the worker host. Today nothing saves it: the head exists
/// only in the worker's worktree.
#[test]
fn a_workflow_edit_park_on_a_remote_worker_leaves_its_head_in_yardds_clone() {
    use std::os::unix::fs::PermissionsExt;

    let harness = FAKE_CLAUDE.replace(
        "echo built > widget.txt",
        "echo built > widget.txt; mkdir -p .github/workflows; echo 'on: push' > .github/workflows/ci.yml",
    );
    let lane = Lane::open("parked-save", "test -f widget.txt", &harness, false);
    // GitHub's refusal of a workflow change from a token without `workflows`.
    let hook = lane.dir.join("remote.git/hooks/pre-receive");
    let script = "#!/bin/sh\nwhile read old new ref; do\n  \
        if git diff --name-only refs/heads/main \"$new\" | grep -q '^.github/workflows/'; then\n    \
        echo 'refusing to allow an App to create or update workflow without workflows permission' >&2\n    \
        exit 1\n  fi\ndone\n";
    fs::write(&hook, script).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    lane.pass();

    let names = lane.names();
    assert!(
        names.contains(&"push.held".to_string()),
        "the push is held: {names:?}"
    );
    let held = lane.payload("push.held");
    let head = held["commit"].as_str().unwrap().to_string();
    let branch = held["branch"].as_str().unwrap().to_string();
    // The job-end save to the wip ref was refused, so yardd's host keeps it
    // (parks.md section 3).
    assert!(!names.contains(&"wip.failed".to_string()), "{names:?}");
    let saves = lane.events();
    let newest = saves.iter().rev().find(|event| event.name == "wip.saved");
    assert_eq!(newest.unwrap().payload["kept"], true);
    // The wip ref still holds an earlier head, never the parked one.
    let wip = git_out(
        &lane.dir.join("remote.git"),
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/yard/wip/{branch}"),
        ],
    );
    assert_ne!(wip, head, "the wip ref holds the parked head");

    // yardd's clone holds the parked head under `refs/yard/parked/<branch>`.
    let clone = lane.config.clones.join(REPO);
    let parked = format!("refs/yard/parked/{branch}");
    assert_eq!(
        git_out(&clone, &["rev-parse", "--verify", "--quiet", &parked]),
        head,
        "yardd's clone ({}) has no {parked}",
        clone.display()
    );
}

#[test]
fn a_bundle_over_the_message_cap_still_reaches_the_taker() {
    // 13 MiB that does not compress, in the parked commit: base64 puts one
    // reply holding it past MAX_LINE.
    let (lane, lanes, store, commit) = parked_with("bundle-over-cap", "push", |worktree| {
        fs::write(worktree.join("big.bin"), noise(13 << 20)).unwrap();
    });
    let output =
        crate::service::server::park_bundle(&store, &lanes, lane.ticket, &switchyard()).unwrap();
    assert_eq!(output.value["commit"], commit.0);
    // The bundle itself holds the commit and its large file.
    let bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        output.value["bundle"].as_str().expect("a bundle"),
    )
    .unwrap();
    let out = lane.dir.join("over-cap.bundle");
    fs::write(&out, bytes).unwrap();
    let fresh = lane.dir.join("fresh-over-cap");
    // The bundle leaves out what the base branch holds: fetch it into a clone
    // of the base.
    let worktree = lane.git.worktree(REPO, lane.ticket).unwrap();
    let origin = git_out(&worktree.path, &["remote", "get-url", "origin"]);
    git(
        &lane.dir,
        &["clone", "--quiet", &origin, fresh.to_str().unwrap()],
    );
    let one = format!("refs/yard/bundle/{}", lane.ticket);
    git(
        &fresh,
        &[
            "fetch",
            "--quiet",
            out.to_str().unwrap(),
            &format!("{one}:refs/heads/got"),
        ],
    );
    assert_eq!(git_out(&fresh, &["rev-parse", "refs/heads/got"]), commit.0);
    let size = git_out(&fresh, &["cat-file", "-s", "refs/heads/got:big.bin"]);
    assert_eq!(size, (13usize << 20).to_string());
}

/// `len` bytes that do not compress.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// A commit the base branch holds goes whole, all its history, for a clone
/// that lacks the base; that history, over one part's size, comes back in
/// parts, and an empty clone fetches the commit from it. The runner's kept
/// file is gone after.
#[test]
fn a_whole_history_over_one_part_comes_back_in_parts() {
    use crate::ports::git::live::bundle::{BUNDLE_PART_MAX, Outgoing};
    let (lane, _, _, _) = parked("bundle-in-parts", "push");
    let ticket = lane.ticket;
    let worktree = lane.git.worktree(REPO, ticket).unwrap();
    fs::write(worktree.path.join("big.bin"), noise(5 << 20)).unwrap();
    let commit = lane.git.commit(&worktree, "Add a big file").unwrap();
    git(
        &worktree.path,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&worktree.path, &["fetch", "--quiet", "origin"]);
    let bundled = lane
        .git
        .park_bundle(REPO, ticket, Outgoing::Commit(commit.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(bundled.commit, commit);
    assert_eq!(bundled.bytes, None);
    let bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        bundled.bundle.unwrap(),
    )
    .unwrap();
    assert!(bytes.len() as u64 > BUNDLE_PART_MAX, "{}", bytes.len());
    let git_dir = git_out(&worktree.path, &["rev-parse", "--absolute-git-dir"]);
    assert!(!Path::new(&git_dir).join("yard-bundle-parts").exists());
    let out = lane.dir.join("parts.bundle");
    fs::write(&out, bytes).unwrap();
    let fresh = lane.dir.join("fresh-empty");
    git(&lane.dir, &["init", "--quiet", fresh.to_str().unwrap()]);
    let one = format!("refs/yard/bundle/{ticket}");
    git(
        &fresh,
        &[
            "fetch",
            "--quiet",
            out.to_str().unwrap(),
            &format!("{one}:refs/heads/got"),
        ],
    );
    assert_eq!(git_out(&fresh, &["rev-parse", "refs/heads/got"]), commit.0);
}

/// Two transfers of one ticket at once each get a whole, valid bundle: the
/// runner's one kept file is not read or removed under the other.
#[test]
fn overlapping_transfers_of_one_ticket_both_succeed() {
    use crate::ports::git::live::bundle::Outgoing;
    let (lane, _, _, _) = parked("bundle-overlap", "push");
    let ticket = lane.ticket;
    let worktree = lane.git.worktree(REPO, ticket).unwrap();
    fs::write(worktree.path.join("big.bin"), noise(9 << 20)).unwrap();
    let commit = lane.git.commit(&worktree, "Add a big file").unwrap();
    git(
        &worktree.path,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&worktree.path, &["fetch", "--quiet", "origin"]);
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    lane.git
                        .park_bundle(REPO, ticket, Outgoing::Commit(commit.clone()))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sizes = Vec::new();
    for result in results {
        let bundled = result.unwrap().unwrap();
        assert_eq!(bundled.commit, commit);
        sizes.push(bundled.bundle.unwrap().len());
    }
    assert!(sizes.iter().all(|s| *s > 9 << 20), "{sizes:?}");
}

/// A transfer of a ticket waits while another of the same ticket holds its
/// lock, and goes on once that one lets go: the order is forced by holding the
/// lock, not left to the scheduler.
#[test]
fn a_transfer_waits_for_another_of_the_same_ticket() {
    use crate::ports::git::live::bundle::Outgoing;
    let (lane, _, _, commit) = parked("bundle-waits", "push");
    let ticket = lane.ticket;
    let held = crate::ports::git::remote::transfer_lock("lane-host", ticket);
    let guard = held.lock().unwrap();
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            lane.git
                .park_bundle(REPO, ticket, Outgoing::Commit(commit.clone()))
        });
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(
                !handle.is_finished(),
                "ran while another transfer held the ticket"
            );
        }
        drop(guard);
        let bundled = handle.join().unwrap().unwrap().unwrap();
        assert_eq!(bundled.commit, commit);
    });
    // Another ticket's transfer is not held up by it.
    let other =
        crate::ports::git::remote::transfer_lock("lane-host", crate::types::TicketId(ticket.0 + 1));
    assert!(other.try_lock().is_ok());
}

/// A second worker, `other-host`, with its own clone and bare repository of
/// the same remote, and yardd's git for it: the same yardd as `lane`'s.
fn other_host(lane: &Lane) -> crate::ports::git::remote::RemoteGit {
    let dir = lane.dir.join("other");
    fs::create_dir_all(&dir).unwrap();
    let remote = lane.dir.join("remote.git");
    let remote = remote.to_str().unwrap();
    let clone = dir.join("worker/clones/example/widgets");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(&dir, &["clone", "--quiet", remote, clone.to_str().unwrap()]);
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone, &["config", key, value]);
    }
    seed_bare(&dir);
    let bare = dir.join("worker/bare/example/widgets");
    git(&bare, &["remote", "set-url", "origin", remote]);

    let shared = Arc::new(Shared::new(1));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let text = yard_text(&lane.dir, &addr).replace("lane-host", "other-host");
    let listener = Listener {
        config: crate::config::Live::from(Config::parse(&text, &lane.dir).unwrap()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let mut config = worker_config(&dir, &addr, RIGHT);
    config.host = "other-host".to_string();
    drop(serve_in_thread(Arc::new(Worker::new(config).unwrap())));
    let workers = shared.workers.clone();
    wait_until("the second worker to register", || {
        workers.get("other-host").is_some()
    });
    let live = crate::cli::live_ports(
        &lane.config,
        &yard_binary(),
        Some(REPO),
        &Default::default(),
    )
    .unwrap();
    crate::ports::git::remote::RemoteGit {
        lane_token: no_lane_token(),
        reopens: Arc::new(|_| Ok(0)),
        workers,
        host: "other-host".to_string(),
        main: "main".to_string(),
        home: live.git,
    }
}

/// A refused workflow save must still make an unpushed head recoverable on
/// another host: a committed head never pushed, and saved uncommitted work.
#[test]
fn a_refused_workflow_save_preserves_an_unpushed_head_for_another_host() {
    use std::os::unix::fs::PermissionsExt;

    for committed in [true, false] {
        let lane = Lane::new("refused-save", "true");
        let ticket = lane.ticket;
        let worktree = lane.git.worktree(REPO, ticket).unwrap();
        let hook = lane.dir.join("remote.git/hooks/pre-receive");
        fs::write(&hook, "#!/bin/sh\necho 'refusing to allow an App to create or update workflow without workflows permission' >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let workflow = ".github/workflows/ci.yml";
        fs::create_dir_all(worktree.path.join(".github/workflows")).unwrap();
        fs::write(worktree.path.join(workflow), "on: push\n").unwrap();
        if committed {
            lane.git.commit(&worktree, "workflow edit").unwrap();
        }

        let error = lane.git.save_wip(&worktree).unwrap_err().to_string();
        assert!(error.contains("without workflows permission"), "{error}");
        let kept = lane.git.keep_refused_save(REPO, ticket, &worktree).unwrap();
        if committed {
            assert_eq!(kept, lane.git.current_head(&worktree).unwrap());
        }

        let other = other_host(&lane);
        let start = crate::ports::git::Start::Kept(kept.clone());
        let located = other.locate(REPO, ticket, &worktree, None, &start).unwrap();
        let crate::ports::git::Located::Rerooted {
            worktree: moved,
            commit,
        } = located
        else {
            panic!("no worktree made on the other host: {located:?}");
        };
        assert!(moved.path.starts_with(lane.dir.join("other")));
        if committed {
            assert_eq!(commit, kept);
        } else {
            assert_eq!(other.restore_saved(&moved).unwrap(), Some(kept.clone()));
        }
        assert_eq!(
            fs::read_to_string(moved.path.join(workflow)).unwrap(),
            "on: push\n"
        );
        // The remote never had the commit: the other host got it from yardd.
        let has = crate::testing::command("git")
            .arg("-C")
            .arg(lane.dir.join("remote.git"))
            .args(["cat-file", "-e", &kept.0])
            .status()
            .unwrap();
        assert!(!has.success(), "the remote was sent {}", kept.0);
    }
}
