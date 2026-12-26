use super::*;

/// A world whose one host runs its jobs through a worker, under `enforce`.
fn worker_world(name: &str, enforce: &str) -> World {
    World::with(name, |text| {
        text.replace(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"keys/lane-host.token\"\n",
        )
        .replace(
            "host = \"lane-host\"\n",
            "host = \"lane-host\"\nworker_listen = \"127.0.0.1:7879\"\n",
        )
        .replace("enforce = \"off\"", &format!("enforce = \"{enforce}\""))
    })
}

/// What the service answers `args` with, refused or not.
fn answer(world: &World, args: &[&str]) -> Result<Output, String> {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(error.text),
    }
}

/// Identities 6: `yard review trust-on` is refused while yardd runs jobs
/// as its own children, while `enforce` is not `on`, and while the store
/// holds a record by `worker:review`; each refusal writes nothing.
#[test]
fn review_trust_on_is_refused_until_nothing_can_pass_as_the_review_worker() {
    let trust_on = ["review", "trust-on"];
    let in_process = World::new("trust-in-process");
    let refused = answer(&in_process, &trust_on).unwrap_err();
    assert!(refused.contains("own children"), "{refused}");
    assert!(!in_process.store.review_trusted().unwrap());

    let warn = worker_world("trust-warn", "warn");
    let refused = answer(&warn, &trust_on).unwrap_err();
    assert!(refused.contains("enforce"), "{refused}");
    assert!(!warn.store.review_trusted().unwrap());

    let traced = worker_world("trust-traced", "on");
    let ticket = traced.ticket("Reviewed as admin", TicketKind::Task);
    let payload = serde_json::json!({
        "job": 1, "review": 1, "commit": "c1", "findings": [], "by": "worker:review"
    });
    traced
        .store
        .append_event(ticket, "review.done", &payload)
        .unwrap();
    let refused = answer(&traced, &trust_on).unwrap_err();
    assert!(refused.contains("worker:review"), "{refused}");
    assert!(!traced.store.review_trusted().unwrap());

    // The amendment of 2026-12-06: refused while a configured repo allows
    // auto-merge, as GitHub answers, which would merge on a `yard/review`
    // posted before trust-on; once it is turned off, trust-on goes through.
    let clean = worker_world("trust-clean", "on");
    let github = || clean.lanes.code_host.lock().unwrap();
    github().set_allows_auto_merge("example/widgets", true);
    let refused = answer(&clean, &trust_on).unwrap_err();
    assert!(
        refused.contains("example/widgets allows auto-merge"),
        "{refused}"
    );
    assert!(!clean.store.review_trusted().unwrap());
    assert_eq!(clean.store.review_epoch().unwrap(), 0);
    github().set_allows_auto_merge("example/widgets", false);
    answer(&clean, &trust_on).unwrap();
    assert_eq!(clean.store.review_epoch().unwrap(), 1);
    assert!(clean.store.review_trusted().unwrap());
    let again = answer(&clean, &trust_on).unwrap_err();
    assert!(again.contains("on already"), "{again}");
}

/// D-63-1, item 3: with trust on, a restart recovers a review that ran on
/// the lane host before `trust-on` as it recovers any job there, and leaves
/// alone one sent to the review worker, which its worker holds.
#[test]
fn a_restart_after_trust_on_recovers_a_lane_hosts_review_and_leaves_the_review_workers() {
    let world = World::new("recover-review-trust");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let before = world.store.new_job(run, a, JobKind::Review).unwrap();
    world.store.trust_reviews("admin").unwrap();
    let sent = world.store.new_job(run, a, JobKind::Review).unwrap();
    world
        .store
        .order_review(&sent.key, &yard::types::CommitSha("c1".to_string()))
        .unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &world.shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let left: Vec<_> = world
        .store
        .unfinished_jobs(a)
        .unwrap()
        .into_iter()
        .map(|job| job.key)
        .collect();
    assert_eq!(left, std::slice::from_ref(&sent.key));
    assert!(!left.contains(&before.key));
}

/// Send `args` with `stdin` as a role, from the role's uid.
fn ask_role(world: &World, token: &str, args: &[&str], stdin: &str) -> Response {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: stdin.to_string(),
        token: Some(token.to_string()),
    };
    world.server().answer_from(&request, role_uid())
}

fn answered(response: Response) -> Output {
    match response {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{error}"),
    }
}

/// Upload `bytes` as `name` the way `yard post --file` does: begin, chunks
/// of at most 512 KiB, end with the hash (D-318-1 part 1).
fn upload_as(world: &World, token: &str, name: &str, bytes: &[u8]) -> i64 {
    use base64::Engine as _;
    let size = bytes.len().to_string();
    let begun = answered(ask_role(
        world,
        token,
        &["file", "begin", "--name", name, "--size", &size],
        "",
    ));
    let upload = begun.value["upload"].as_i64().unwrap().to_string();
    let mut offset = 0;
    for chunk in bytes.chunks(yard::store::CHUNK_MAX_BYTES) {
        let at = offset.to_string();
        let text = base64::engine::general_purpose::STANDARD.encode(chunk);
        answered(ask_role(
            world,
            token,
            &["file", "chunk", &upload, "--offset", &at],
            &text,
        ));
        offset += chunk.len();
    }
    let hash = yard::service::owner::sha256_hex(bytes);
    let ended = answered(ask_role(
        world,
        token,
        &["file", "end", &upload, "--hash", &hash],
        "",
    ));
    ended.value["id"].as_i64().unwrap()
}

/// A world whose database disk has no floor, so an upload does not depend
/// on the free space of the machine running the tests.
fn files_world(name: &str) -> World {
    enforcing_with(
        name,
        "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n",
    )
}

/// Console 43: a role's files go up in chunks on the socket, a post takes
/// them by id, and `yard read` and `yard file get` give them back. A role
/// may not read another's waiting upload, remove another's file, or purge.
#[test]
fn a_role_posts_reads_and_removes_its_files_on_the_socket() {
    let world = files_world("files-role");
    let surveyor = role_token(&world, "surveyor");
    let flywheel = role_token(&world, "flywheel");

    // Over one chunk, to see the parts join.
    let big: Vec<u8> = b"# notes\n".repeat(80_000);
    let notes = upload_as(&world, &surveyor, "notes.md", &big);
    let id = notes.to_string();
    let post = answered(ask_role(
        &world,
        &surveyor,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "see",
            "--file-id",
            &id,
        ],
        "",
    ));
    let post = post.value["id"].as_i64().unwrap().to_string();
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &post], ""));
    assert_eq!(read.value["files"][0]["id"], json!(notes));
    assert_eq!(read.value["files"][0]["kind"], json!("markdown"));
    assert!(
        read.notes
            .iter()
            .any(|line| line.starts_with(&format!("file\t{id}\tmarkdown\t"))),
        "{:?}",
        read.notes
    );

    // Another role reads it back in parts.
    let mut got = Vec::new();
    loop {
        use base64::Engine as _;
        let at = got.len().to_string();
        let part = answered(ask_role(
            &world,
            &flywheel,
            &["file", "read", &id, "--offset", &at, "--length", "524288"],
            "",
        ));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(part.value["bytes"].as_str().unwrap())
            .unwrap();
        if bytes.is_empty() {
            break;
        }
        got.extend(bytes);
    }
    assert_eq!(got, big);

    // `yard file get` names a local path: the client writes it, yardd never.
    let out = refusal(ask_role(
        &world,
        &flywheel,
        &["file", "get", &id, "--out", "/tmp/x"],
        "",
    ));
    assert!(out.contains("out"), "{out}");
    let path = refusal(ask_role(
        &world,
        &surveyor,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "x",
            "--file",
            "/etc/hosts",
        ],
        "",
    ));
    assert!(path.contains("file"), "{path}");

    // Another's waiting upload is not readable; another's file not removable.
    let waiting = upload_as(&world, &flywheel, "w.txt", b"waiting").to_string();
    let error = refusal(ask_role(
        &world,
        &surveyor,
        &["file", "read", &waiting, "--offset", "0", "--length", "10"],
        "",
    ));
    assert!(error.contains("no file"), "{error}");
    let error = refusal(ask_role(&world, &flywheel, &["file", "rm", &id], ""));
    assert!(error.contains("remove"), "{error}");
    let error = refusal(ask_role(&world, &flywheel, &["file", "purge"], ""));
    assert!(error.contains("purge"), "{error}");

    // Its sender removes it: the read still lists it, marked removed, and it
    // is no longer served.
    answered(ask_role(&world, &surveyor, &["file", "rm", &id], ""));
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &post], ""));
    assert_eq!(read.value["files"][0]["id"], json!(notes));
    assert_eq!(read.value["files"][0]["removed"], json!(true));
    assert!(
        read.notes
            .iter()
            .any(|line| line.starts_with(&format!("file\t{id}\tmarkdown\t"))
                && line.ends_with("\tremoved")),
        "{:?}",
        read.notes
    );
    let error = refusal(ask_role(
        &world,
        &flywheel,
        &["file", "read", &id, "--offset", "0", "--length", "10"],
        "",
    ));
    assert!(error.contains("no file"), "{error}");

    // A post with no file carries an empty `files`.
    let bare = answered(ask_role(
        &world,
        &surveyor,
        &[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "bare",
        ],
        "",
    ));
    let bare = bare.value["id"].as_i64().unwrap().to_string();
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &bare], ""));
    assert_eq!(read.value["files"], json!([]), "{}", read.value);
}

/// An eleventh file, an unknown id or a used one refuses the whole post.
#[test]
fn a_post_with_an_eleventh_unknown_or_used_file_is_refused_whole() {
    let world = files_world("files-refused");
    let surveyor = role_token(&world, "surveyor");
    let ids: Vec<String> = (0..11)
        .map(|n| {
            upload_as(
                &world,
                &surveyor,
                &format!("{n}.txt"),
                format!("{n}").as_bytes(),
            )
            .to_string()
        })
        .collect();
    let post = |ids: &[String]| {
        let mut args = vec![
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "x",
        ];
        for id in ids {
            args.extend(["--file-id", id.as_str()]);
        }
        ask_role(&world, &surveyor, &args, "")
    };
    let eleven = refusal(post(&ids));
    assert!(eleven.contains("at most 10"), "{eleven}");
    refusal(post(&["999".to_string()]));
    answered(post(&ids[..1]));
    let used = refusal(post(&ids[..1]));
    assert!(used.contains(&ids[0]), "{used}");
    let posts = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
}

/// t-837: under `enforce = "on"`, admin's `file begin/chunk/end --by <role>`
/// is admitted (the upload is the role's, as the post `--from` it will be);
/// a role's `--by` naming another is still refused.
#[test]
fn admin_uploads_a_file_as_a_role_under_enforce_on_and_a_role_may_not() {
    let world = files_world("files-admin-as-role");
    let surveyor = role_token(&world, "surveyor");
    let admin = |args: &[&str]| ask_as(&world, args, own(), None);
    let begun = answered(admin(&[
        "file", "begin", "--name", "a.png", "--size", "3", "--by", "surveyor",
    ]));
    assert!(begun.value["upload"].as_i64().is_some(), "{}", begun.value);
    let error = refusal(ask_role(
        &world,
        &surveyor,
        &[
            "file", "begin", "--name", "a.png", "--size", "3", "--by", "flywheel",
        ],
        "",
    ));
    assert!(error.contains("names flywheel"), "{error}");
}
