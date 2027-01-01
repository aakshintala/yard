use super::*;
use crate::cli::Cli;

/// The store's answers, fixed: the claim's holder, the last park and
/// whether the PR merged, the same for every ticket.
#[derive(Default)]
struct Fixed {
    holder: Option<&'static str>,
    park: Option<ParkReason>,
    merged: bool,
    broken: bool,
    /// Whether yardd sent the review worker a job on `o/r`.
    review: bool,
}

impl Fixed {
    fn get<T>(&self, value: T) -> Result<T, StoreError> {
        match self.broken {
            true => Err(StoreError::NoTicket(TicketId(1))),
            false => Ok(value),
        }
    }
}

impl Facts for Fixed {
    fn holder(&self, _: TicketId) -> Result<Option<String>, StoreError> {
        self.get(self.holder.map(str::to_string))
    }
    fn last_park(&self, _: TicketId) -> Result<Option<ParkReason>, StoreError> {
        self.get(self.park)
    }
    fn merged(&self, _: TicketId) -> Result<bool, StoreError> {
        self.get(self.merged)
    }
    fn repo(&self, _: TicketId) -> Result<String, StoreError> {
        self.get("o/r".to_string())
    }
    fn review_grant(
        &self,
        repo: &str,
        job: Option<&str>,
    ) -> Result<Result<(), String>, StoreError> {
        let granted = self.review && repo == "o/r" && job == Some("t-1-review-1-1");
        self.get(
            granted
                .then_some(())
                .ok_or_else(|| "no receipt".to_string()),
        )
    }

    // Every commitment and lesson is surveyor's.
    fn commitment_role(&self, _: i64) -> Result<String, StoreError> {
        self.get("surveyor".to_string())
    }
    fn lesson_role(&self, _: i64) -> Result<String, StoreError> {
        self.get("surveyor".to_string())
    }
}

/// The example config: no `[roles]` table, so the three built-ins. Parsed
/// once for every test: the tables ask it for each actor of each row.
fn config() -> &'static Config {
    static CONFIG: std::sync::LazyLock<Config> = std::sync::LazyLock::new(|| {
        let text = crate::config::testing::full("yard.db");
        Config::parse(&text, std::path::Path::new("")).unwrap()
    });
    &CONFIG
}

#[test]
fn outside_ask_is_role_only_even_before_identity_enforcement() {
    let args = [
        "outside",
        "ask",
        "--from",
        "surveyor",
        "--repo",
        "other/project",
        "--login",
        "posting-owner",
        "--issue",
        "1",
        "--text-file",
        "-",
    ];
    row(&args, &Fixed::default(), "--yyy----");
    let cmd = command(&args);
    assert!(always_applied(&cmd));
    assert!(!owner_token_may(&cmd));
}

#[test]
fn page_check_is_for_roles_owner_and_admin_only() {
    for args in [
        ["page", "check", "page.json"],
        ["page", "fill", "page.json"],
    ] {
        row(&args, &Fixed::default(), "yyyyy----");
        assert!(always_applied(&command(&args)));
        assert!(owner_token_may(&command(&args)));
    }
    row(&["page", "list"], &Fixed::default(), "yyyyy----");
}

/// pages.md, "Named pages": a page is kept by a role under its own name
/// alone, and admin only removes; both hold under every `enforce` value.
#[test]
fn a_named_page_is_written_by_its_own_role_and_removed_by_admin_too() {
    let facts = Fixed::default();
    for (args, allowed) in [
        (&["page", "put", "spend", "page.json"][..], "--yyy----"),
        (&["page", "remove", "spend"], "-yyyy----"),
    ] {
        row(args, &facts, allowed);
        assert!(always_applied(&command(args)));
        assert!(!owner_token_may(&command(args)));
        let other: Vec<_> = args.iter().copied().chain(["--by", "surveyor"]).collect();
        let flywheel = Actor::Identity("role:flywheel".to_string());
        let refused = authorize(&flywheel, &command(&other), &facts, config()).unwrap_err();
        assert!(refused.0.contains("as another role"), "{refused}");
    }
}

fn command(args: &[&str]) -> Command {
    let args = ["yard", "--config", "c"].iter().chain(args);
    Cli::try_parse_from(args).unwrap().command
}

/// The table's columns, in its order, and one actor no column covers.
fn actors() -> Vec<Actor> {
    let identity = |name: &str| Actor::Identity(name.to_string());
    vec![
        Actor::Owner,
        Actor::Admin,
        identity("role:surveyor"),
        identity("role:flywheel"),
        identity("role:switchyard"),
        identity("lane:t-1"),
        identity("worker:mac"),
        identity("worker:review"),
        Actor::Uid(501),
    ]
}

/// Assert one row: `allowed` holds a `y` for each column that may run
/// `args`, in the order of [`actors`].
fn row(args: &[&str], facts: &Fixed, allowed: &str) {
    let command = command(args);
    let seen: String = actors()
        .iter()
        .map(|actor| match authorize(actor, &command, facts, config()) {
            Ok(()) => 'y',
            Err(_) => '-',
        })
        .collect();
    assert_eq!(
        seen, allowed,
        "{args:?}: owner admin surveyor flywheel switchyard lane worker review uid"
    );
}

#[test]
fn only_owner_and_admin_place_and_move_roles() {
    let none = Fixed::default();
    row(&["role", "host", "flywheel", "box"], &none, "yy-------");
    let start = ["role", "host", "flywheel", "box", "--subject", "topic:1"];
    row(&start, &none, "yy-------");
    let moved = [
        "role",
        "move",
        "flywheel",
        "--subject",
        "topic:1",
        "--host",
        "box",
    ];
    row(&moved, &none, "yy-------");
    let lost = [&moved[..], &["--abandon-lost", "--confirm"]].concat();
    row(&lost, &none, "yy-------");
    assert!(always_applied(&command(&start)));
    assert!(always_applied(&command(&moved)));
    let held = ["activation", "resume", "--host", "box"];
    row(&held, &none, "yy-------");
}

#[test]
fn only_owner_and_admin_resume_the_activation_host() {
    row(&["activation", "resume"], &Fixed::default(), "yy-------");
    assert!(always_applied(&command(&["activation", "resume"])));
}

/// Facts under which a lane's and a worker's conditions hold for t-1.
fn holding() -> Fixed {
    Fixed {
        holder: Some("run@mac"),
        park: Some(ParkReason::CiFailed),
        merged: true,
        broken: false,
        review: false,
    }
}

#[test]
fn status_note_is_restricted_to_roles_owner_and_admin() {
    let note = command(&["status", "--note", "example/widgets"]);
    row(
        &["status", "--note", "example/widgets"],
        &holding(),
        "yyyyy----",
    );
    assert!(always_applied(&note));
    assert!(!always_applied(&command(&["status"])));
}

/// Only a role records an owner answer given in its session: the
/// console owner, admin, a lane, a worker and the review worker are
/// refused, under every `enforce` value.
#[test]
fn only_a_role_records_an_owner_answer_given_in_session() {
    let facts = holding();
    let answer = ["answer", "t-1", "--owner-said", "Yes, ship it."];
    let record = [
        "decision",
        "record",
        "--asked",
        "May I?",
        "--covers",
        "the ship",
        "--life",
        "once",
        "--owner-said",
        "No.",
        "--ticket",
        "t-1",
    ];
    //                         oasfslwru
    row(&answer, &facts, "--yyy----");
    row(&record, &facts, "--yyy----");
    assert!(always_applied(&command(&answer)));
    assert!(always_applied(&command(&record)));
    assert!(!always_applied(&command(&["answer", "t-1", "--text", "x"])));
    assert!(always_applied(&command(&[
        "ticket", "edit", "t-1", "--at", "1", "--title", "x"
    ])));
}

/// `ticket new --host` files a mark as `ticket mark` does: a worker, the
/// owner and a lane are refused it, and the row holds under every `enforce`.
#[test]
fn ticket_new_with_a_host_holds_under_every_enforce_and_refuses_worker_and_owner() {
    let facts = holding();
    let with = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--host",
        "h",
    ];
    assert!(always_applied(&command(&with)));
    assert!(!always_applied(&command(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T"
    ])));
    let worker = Actor::Identity("worker:h".to_string());
    assert!(authorize(&worker, &command(&with), &facts, config()).is_err());
}

/// A lane or worker may not queue or stop a role's activation, and the
/// row holds under every `enforce` value: it has no warn period.
#[test]
fn activation_start_and_stop_are_refused_to_a_lane_and_hold_under_every_enforce() {
    let facts = holding();
    let start = [
        "activation",
        "start",
        "--role",
        "flywheel",
        "--subject",
        "post:1",
    ];
    let stop = ["activation", "stop", "A-1"];
    row(&start, &facts, "yyyyy----");
    row(&stop, &facts, "yyyyy----");
    assert!(always_applied(&command(&start)));
    assert!(always_applied(&command(&stop)));
    assert!(!always_applied(&command(&["activation", "list"])));
}

/// A helper job is a role's (harness.md section 1, H9): a lane, a
/// worker, the owner and admin may neither start one nor wait for one,
/// under every `enforce` value. The store holds a start to the
/// activation behind the token.
#[test]
fn helper_jobs_are_a_roles_and_refused_to_a_lane_under_every_enforce() {
    let facts = holding();
    let run = ["job", "run", "--model", "model-a", "--prompt-file", "p.md"];
    let edit = [
        "job",
        "run",
        "--model",
        "model-a",
        "--prompt-file",
        "p.md",
        "--edit",
        "--repo",
        "example/widgets",
    ];
    let wait = ["job", "wait", "7"];
    let output = ["job", "output", "7"];
    let kill = ["job", "kill", "7"];
    // A start is a role's here; yardd holds it to an activation or the
    // chief, and `--edit` to the chief (t-1211). A wait or kill is its
    // caller's or admin's, and yardd holds a role to its own jobs.
    //                      oasfslwru
    row(&run, &facts, "--yyy----");
    row(&edit, &facts, "--yyy----");
    row(&wait, &facts, "-yyyy----");
    row(&output, &facts, "-yyyy----");
    row(&kill, &facts, "-yyyy----");
    for args in [&run[..], &edit, &wait, &output, &kill] {
        assert!(always_applied(&command(args)));
    }
}

/// D-1211-1, 1: the owner-held token runs, waits for and cancels its own
/// helper jobs, edit jobs too, rotates itself and reads; every write is
/// refused it, as is every other job command.
#[test]
fn the_owner_token_runs_its_jobs_and_reads_and_writes_nothing_else() {
    let facts = holding();
    let owner = Actor::Identity("owner".to_string());
    let may = |args: &[&str]| authorize(&owner, &command(args), &facts, config()).is_ok();
    for args in [
        &["job", "run", "--model", "m", "--prompt-file", "p.md"][..],
        &[
            "job",
            "run",
            "--model",
            "m",
            "--prompt-file",
            "p.md",
            "--edit",
            "--repo",
            "example/widgets",
            "--gate",
            "cargo test",
        ],
        &["job", "wait", "7"],
        &["job", "output", "7"],
        &["job", "output", "7", "--file", "stdout"],
        &["job", "kill", "7"],
        &["job", "log", "7"],
        &["token", "rotate"],
        &["ticket", "show", "t-1"],
        &["status"],
        &["card", "check", "card.json"],
    ] {
        assert!(may(args), "{args:?}");
    }
    for args in [
        &["note", "t-1", "--text", "hi"][..],
        &["activation", "stop", "3"],
        &["status", "--note", "example/widgets"],
        &["token", "issue", "--identity", "owner"],
    ] {
        assert!(!may(args), "{args:?}");
    }
}

#[test]
fn owner_token_refuses_status_and_card_writes() {
    let facts = holding();
    let owner = Actor::Identity("owner".to_string());
    let allowed: Vec<_> = [
        &["status", "--role", "surveyor", "--doing", "working"][..],
        &["card", "withdraw", "1", "--by", "surveyor", "--why", "moot"],
    ]
    .into_iter()
    .filter(|args| authorize(&owner, &command(args), &facts, config()).is_ok())
    .collect();
    assert!(
        allowed.is_empty(),
        "owner token permitted writes: {allowed:?}"
    );
}

/// harness.md section 2 (H6): a note to the lane is a role's or the
/// owner's, never a lane's, under every `enforce` value; and so is every
/// other post (console-api.md, The board, "Who may post").
#[test]
fn every_post_is_refused_to_a_lane_under_every_enforce() {
    let facts = holding();
    let note = [
        "post",
        "--from",
        "surveyor",
        "--to",
        "lane",
        "--kind",
        "post",
        "--ticket",
        "t-1",
        "--text",
        "merge main",
    ];
    //                       oasfslwru
    row(&note, &facts, "yyyyy----");
    assert!(always_applied(&command(&note)));
    let other = [
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "x",
    ];
    row(&other, &facts, "yyyyy----");
    // A post to a role is a lane's refusal alone, which `Server::refuse`
    // holds whatever `enforce`; for any other caller it follows `enforce`.
    assert!(!always_applied(&command(&other)));
}

/// The import is admin or a role, under every `enforce` value.
#[test]
fn the_import_is_for_a_role_or_admin_and_always_applied() {
    let facts = holding();
    let import = ["import", "github", "example/widgets", "--dry-run"];
    //                          oasfslwru
    row(&import, &facts, "-yyyy----");
    assert!(always_applied(&command(&import)));
}

/// The export and a return are admin or a role, under every `enforce`
/// value (move.md sections 6 and 8).
#[test]
fn the_export_and_a_return_are_for_a_role_or_admin_and_always_applied() {
    let facts = holding();
    let export = ["export", "github", "example/widgets"];
    let back = ["ticket", "return", "t-1", "--why", "out of scope"];
    //                          oasfslwru
    row(&export, &facts, "-yyyy----");
    row(&back, &facts, "-yyyy----");
    assert!(always_applied(&command(&export)));
    assert!(always_applied(&command(&back)));
}

/// The archive is for a role, the owner or admin, under every `enforce`
/// value: it has no warn period.
#[test]
fn the_archive_is_for_a_role_the_owner_or_admin_and_always_applied() {
    let facts = holding();
    let search = ["archive", "search", "D-1-2"];
    let show = ["archive", "show", "example/widgets#1"];
    //                         oasfslwru
    row(&search, &facts, "yyyyy----");
    row(&show, &facts, "yyyyy----");
    assert!(always_applied(&command(&search)));
    assert!(always_applied(&command(&show)));
}

/// Search and query are for a role, the owner or admin, under every
/// `enforce` value: a lane's token is refused both (roles.md, section 10).
#[test]
fn search_and_query_are_for_a_role_the_owner_or_admin_and_always_applied() {
    let facts = holding();
    let search = ["search", "flake", "--kind", "journal"];
    let query = ["query", "SELECT 1"];
    let schema = ["query", "--schema"];
    //                         oasfslwru
    row(&search, &facts, "yyyyy----");
    row(&query, &facts, "yyyyy----");
    row(&schema, &facts, "yyyyy----");
    for words in [&search[..], &query[..], &schema[..]] {
        assert!(always_applied(&command(words)));
    }
}

/// The session log's reads are the owner's, admin's, a role's and a
/// lane's, whose reads the store holds to the job its token names;
/// a worker, the review worker and a caller with no token, as a helper
/// job is, are refused, under every `enforce` value (harness.md
/// section 3).
#[test]
fn the_session_log_is_read_by_the_owner_a_role_and_a_lane_and_always_applied() {
    let facts = holding();
    let list = ["session", "list", "--ticket", "t-1"];
    let show = ["session", "show", "3", "--kind", "tool"];
    let search = ["session", "search", "flake", "--since", "2d"];
    //                         oasfslwru
    row(&list, &facts, "yyyyyy---");
    row(&show, &facts, "yyyyyy---");
    row(&search, &facts, "yyyyyy---");
    for words in [&list[..], &show[..], &search[..]] {
        assert!(always_applied(&command(words)));
    }
}

#[test]
fn every_row_of_the_table_for_every_column() {
    let facts = holding();
    //                                              oasfslwru
    row(&["ticket", "show", "t-1"], &facts, "yyyyyyyy-");
    row(&["ticket", "list"], &facts, "yyyyyyyy-");
    row(&["ticket", "ready"], &facts, "yyyyyyyy-");
    row(&["events", "t-1"], &facts, "yyyyyyyy-");
    row(&["status"], &facts, "yyyyyyyy-");
    row(&["settings"], &facts, "-yyyy----");
    let apply = ["role", "charter", "apply", "r", "--decision", "P-1"];
    row(&apply, &facts, "--yyy----");
    // Setting a role's status line: the caller's name is checked against
    // `--role` outside the table, like `--by`.
    row(
        &["status", "--role", "surveyor", "--doing", "D"],
        &facts,
        "yyyyyyyy-",
    );
    row(
        &[
            "ticket",
            "new",
            "--repo",
            "o/r",
            "--summary",
            "S",
            "--title",
            "T",
        ],
        &facts,
        "-yyyyy---",
    );
    // A worker files none, whatever its shape.
    row(
        &[
            "ticket",
            "new",
            "--repo",
            "o/r",
            "--summary",
            "S",
            "--title",
            "T",
            "--kind",
            "bug",
        ],
        &facts,
        "-yyyyy---",
    );
    row(
        &["ticket", "close", "t-1", "--note", "split"],
        &facts,
        "yyyyy-y--",
    );
    row(&["ticket", "tier", "t-1", "deep"], &facts, "-yyyy----");
    row(&["ticket", "mark", "t-1", "run"], &facts, "-yyyy----");
    row(&["ticket", "reopen", "t-1"], &facts, "-yyyy----");
    // Order O1: any role sets any level; a lane sets none, at creation
    // or after.
    for level in ["urgent", "normal", "low"] {
        let args = ["ticket", "priority", "t-1", level, "--why", "w"];
        row(&args, &facts, "yyyyy----");
    }
    row(
        &[
            "ticket",
            "new",
            "--repo",
            "o/r",
            "--summary",
            "S",
            "--title",
            "T",
            "--priority",
            "low",
        ],
        &facts,
        "-yyyy----",
    );
    // Order O3: the same for the fixes-main mark.
    row(
        &["ticket", "fixes-main", "t-1", "--why", "w"],
        &facts,
        "yyyyy----",
    );
    row(
        &["ticket", "fixes-main", "t-1", "--clear"],
        &facts,
        "yyyyy----",
    );
    row(
        &[
            "ticket",
            "new",
            "--repo",
            "o/r",
            "--summary",
            "S",
            "--title",
            "T",
            "--fixes-main",
            "--why",
            "w",
        ],
        &facts,
        "-yyyy----",
    );
    row(
        &["ticket", "block", "t-1", "--by", "t-2"],
        &facts,
        "-yyyy----",
    );
    row(
        &["ticket", "unblock", "t-1", "--by", "t-2"],
        &facts,
        "-yyyy----",
    );
    // A role or the console owner may set holds, labels and a milestone.
    row(
        &["ticket", "hold", "t-1", "--until", "2026-12-25"],
        &facts,
        "yyyyy----",
    );
    row(&["ticket", "hold", "t-1", "--clear"], &facts, "yyyyy----");
    row(&["ticket", "label", "t-1", "bug"], &facts, "yyyyy----");
    // move.md section 4a: every role files a capture; no lane or worker.
    row(
        &[
            "ticket",
            "capture",
            "t-1",
            "--title",
            "T",
            "--summary",
            "S",
            "--body-file",
            "-",
        ],
        &facts,
        "-yyyy----",
    );
    row(
        &["ticket", "milestone", "t-1", "--clear"],
        &facts,
        "yyyyy----",
    );
    row(&["claim", "t-1", "--lease-secs", "60"], &facts, "-y----y--");
    row(&["run", "t-1"], &facts, "-yyyyyy--");
    row(&["ack", "t-1"], &facts, "-yyyy----");
    row(&["check", "forget", "t-1"], &facts, "-yyyy----");
    row(
        &["pipeline", "check", "p.toml", "--against-open"],
        &facts,
        "-yyyy----",
    );
    row(
        &["ticket", "place", "t-1", "merge", "--decision", "D-1-1"],
        &facts,
        "-yyyy----",
    );
    row(&["unpark", "t-1"], &facts, "yyyyyy---");
    row(&["answer", "t-1", "--text", "A"], &facts, "-yyyy----");
    row(&["settle", "t-1", "3", "--text", "R"], &facts, "-yyyy----");
    row(
        &["finding", "cause", "3", "implementation", "--text", "R"],
        &facts,
        "-yyyy----",
    );
    // Any role or admin orders milestones; a lane never.
    row(
        &["milestone", "rank", "v1", "1", "--why", "W"],
        &facts,
        "-yyyy----",
    );
    assert!(always_applied(&command(&[
        "milestone",
        "rank",
        "v1",
        "1",
        "--why",
        "W"
    ])));
    row(&["milestone", "list"], &facts, "yyyyyyyy-");
    row(&["pause"], &facts, "yyyyy----");
    row(&["resume"], &facts, "yyyyy----");
    row(&["resume", "--why", "W"], &facts, "yyyyy----");
    row(
        &["caps", "--host", "lane-host", "--lanes", "3"],
        &facts,
        "-yyyy----",
    );
    // settings.md: every role and admin; a lane and a worker never,
    // whatever `enforce`.
    row(
        &["set", "waits.ci_minutes", "90", "--why", "W"],
        &facts,
        "-yyyy----",
    );
    row(
        &["set", "waits.ci_minutes", "--clear", "--why", "W"],
        &facts,
        "-yyyy----",
    );
    row(&["settings"], &facts, "-yyyy----");
    assert!(always_applied(&command(&[
        "set",
        "models.fix",
        "[\"a\"]",
        "--why",
        "W"
    ])));
    assert!(always_applied(&command(&["settings"])));
    row(&["job", "stop", "t-1", "--why", "W"], &facts, "-yyyy----");
    row(&["job", "cancel", "t-1", "--why", "W"], &facts, "-yyyy----");
    // A lane may not move its own job to other tools.
    row(&["job", "retool", "4", "--why", "W"], &facts, "-yyyy----");
    row(&["job", "show", "4"], &facts, "-yyyy----");
    row(&["job", "list"], &facts, "yyyyy----");
    row(&["role", "list"], &facts, "yyyyy----");
    row(&["role", "show", "flywheel"], &facts, "yyyyy----");
    row(&["tools", "deploy", "abc123"], &facts, "-yyyy----");
    assert!(always_applied(&command(&["tools", "deploy", "abc123"])));
    row(&["deploy", "pick"], &facts, "-yyyy----");
    assert!(always_applied(&command(&["deploy", "pick"])));
    row(&["deploy", "status"], &facts, "-yyyy----");
    // The chief too: `only_admin_and_the_chief_change_a_deploy`.
    row(&["deploy", "start"], &facts, "-y-------");
    row(&["deploy", "stop"], &facts, "-y-------");
    row(&["deploy", "rollback"], &facts, "-y-------");
    assert!(always_applied(&command(&[
        "job", "stop", "t-1", "--why", "W"
    ])));
    assert!(always_applied(&command(&[
        "caps",
        "--host",
        "lane-host",
        "--lanes",
        "1"
    ])));
    row(
        &[
            "post", "--from", "x", "--to", "all", "--kind", "post", "--text", "T",
        ],
        &facts,
        "yyyyy----",
    );
    row(
        &[
            "post", "--from", "x", "--to", "all", "--kind", "decision", "--text", "T",
        ],
        &facts,
        "yyyyy----",
    );
    row(&["read", "--for", "x"], &facts, "yyyyyy---");
    // `export --topic` is a read: allowed to exactly whom `read` is.
    row(&["export", "--topic", "1"], &facts, "yyyyyy---");
    assert!(!always_applied(&command(&["export", "--topic", "1"])));
    row(&["wait", "--for", "x", "--after", "0"], &facts, "yyyyyy---");
    row(&["resolve", "1", "--by", "x"], &facts, "yyyyy----");
    // Channels: a role or the owner, never a lane.
    row(&["work", "list"], &facts, "yyyyyyyy-");
    let open = ["work", "open", "--name", "N", "--slug", "n", "--scope", "S"];
    row(&open, &facts, "yyyyy----");
    let edit = ["work", "edit", "n", "--name", "M"];
    row(&edit, &facts, "yyyyy----");
    assert!(always_applied(&command(&edit)));
    // A job or a worker is told who may.
    for name in ["lane:t-1", "reviewer:t-1", "helper:t-1", "worker:review"] {
        let actor = Actor::Identity(name.to_string());
        let refusal = authorize(&actor, &command(&edit), &facts, config()).unwrap_err();
        assert!(
            refusal.0.contains("a role that opened it"),
            "{name}: {}",
            refusal.0
        );
    }
    row(&["topic", "place", "1", "--work", "n"], &facts, "yyyyy----");
    row(&["topic", "place", "1", "--general"], &facts, "yyyyy----");
    row(
        &["token", "issue", "--identity", "surveyor"],
        &facts,
        "-y-------",
    );
    row(&["commitment", "list"], &facts, "yyyyyyyy-");
    row(
        &[
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "ticket:1:closed",
            "--then",
            "T",
        ],
        &facts,
        "-yy------",
    );
    // C-1 is surveyor's.
    row(&["commitment", "done", "C-1"], &facts, "-yy------");
    row(
        &["commitment", "drop", "C-1", "--why", "W"],
        &facts,
        "-yy------",
    );
    row(
        &["commitment", "mark", "C-1", "--normal-model"],
        &facts,
        "-yy------",
    );
    row(&["token", "list"], &facts, "-y-------");
    row(&["token", "revoke", "--all"], &facts, "-y-------");
}

#[test]
fn lessons_misses_and_session_days_by_their_rows() {
    let facts = holding();
    //                                              oasfslwru
    row(&["lesson", "list"], &facts, "yyyyyyyy-");
    row(
        &[
            "lesson",
            "add",
            "--role",
            "flywheel",
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            "P-1",
            "--text",
            "x",
        ],
        &facts,
        "-y-y-----",
    );
    // L-1 is surveyor's.
    row(
        &["lesson", "retire", "L-1", "--why", "x"],
        &facts,
        "-yy------",
    );
    row(
        &[
            "lesson",
            "rescope",
            "L-1",
            "--scope",
            "always",
            "--evidence",
            "P-1",
        ],
        &facts,
        "-yy------",
    );
    row(
        &[
            "miss", "P-1", "--kind", "context", "--why", "x", "--by", "owner",
        ],
        &facts,
        "yyyyy----",
    );
    row(
        &[
            "session",
            "record",
            "--role",
            "coordinator",
            "--day",
            "2026-12-01",
            "--in",
            "1",
            "--cache-read",
            "1",
            "--cache-write",
            "1",
            "--out",
            "1",
            "--wall-ms",
            "1",
            "--turns",
            "1",
        ],
        &facts,
        "-yyyy----",
    );
}

/// Identities ticket 13: the rows the later designs added. A note, a
/// park move and a miss are any role's; a lane reads the board and
/// posts nothing; a role acts only on its own commitments and lessons.
#[test]
fn the_rows_the_later_designs_added() {
    let facts = holding();
    //                                                      oasfslwru
    row(&["note", "t-1", "--text", "T"], &facts, "-yyyy----");
    row(
        &["park", "move", "t-1", "--to", "surveyor", "--why", "W"],
        &facts,
        "yyyyy----",
    );
    row(
        &["miss", "P-1", "--kind", "context", "--why", "x"],
        &facts,
        "yyyyy----",
    );
    // A lane: `read` and `wait`, never `post` or `resolve`, whatever the
    // post's kind.
    for kind in ["post", "question", "alert", "decision"] {
        let post = [
            "post", "--from", "x", "--to", "all", "--kind", kind, "--text", "T",
        ];
        row(&post, &facts, "yyyyy----");
    }
    // Nor a reply in any thread, which any role and the owner may post.
    let reply = [
        "post",
        "--from",
        "x",
        "--reply-to",
        "1",
        "--kind",
        "post",
        "--text",
        "T",
    ];
    row(&reply, &facts, "yyyyy----");
    // Subscribing and unsubscribing: a role's or the owner's, never a lane's.
    row(&["topic", "subscribe", "1"], &facts, "yyyyy----");
    row(&["topic", "unsubscribe", "1"], &facts, "yyyyy----");
    row(&["read", "--for", "x"], &facts, "yyyyyy---");
    row(&["resolve", "1", "--by", "x"], &facts, "yyyyy----");
    // A check's log: the server narrows the roles to the repo's and the chief.
    row(&["job", "log", "7"], &facts, "yyyyy----");
    // Lists are open to everyone.
    row(
        &["commitment", "list", "--role", "flywheel"],
        &facts,
        "yyyyyyyy-",
    );
    row(
        &["lesson", "list", "--role", "flywheel"],
        &facts,
        "yyyyyyyy-",
    );
}

/// A role sets its own mark, admin any role's, and nobody else; anyone
/// reads one.
#[test]
fn a_role_sets_only_its_own_mark_and_admin_any() {
    let facts = holding();
    let flywheel = Actor::Identity("role:flywheel".to_string());
    let set = |role: &str| command(&["role", "mark", "--role", role, "--glyph", "star"]);
    assert_eq!(
        authorize(&flywheel, &set("flywheel"), &facts, config()),
        Ok(())
    );
    assert_eq!(
        authorize(
            &flywheel,
            &command(&["role", "mark", "--colour", "teal"]),
            &facts,
            config()
        ),
        Ok(())
    );
    let refused = authorize(&flywheel, &set("surveyor"), &facts, config()).unwrap_err();
    assert!(refused.0.contains("another role"), "{refused}");
    assert_eq!(
        authorize(&Actor::Admin, &set("surveyor"), &facts, config()),
        Ok(())
    );
    assert!(authorize(&Actor::Owner, &set("surveyor"), &facts, config()).is_err());
    let read = command(&["role", "mark", "--role", "surveyor"]);
    assert_eq!(authorize(&flywheel, &read, &facts, config()), Ok(()));
    assert!(always_applied(&set("flywheel")));
}

/// A role sets its own picture and no one else's; the owner and admin
/// set none with `yard role picture`.
#[test]
fn a_role_sets_only_its_own_picture() {
    let facts = holding();
    let flywheel = Actor::Identity("role:flywheel".to_string());
    let set = |by: &str| command(&["role", "picture", "face.png", "--by", by]);
    assert_eq!(
        authorize(&flywheel, &set("flywheel"), &facts, config()),
        Ok(())
    );
    let refused = authorize(&flywheel, &set("surveyor"), &facts, config()).unwrap_err();
    assert!(refused.0.contains("another name's picture"), "{refused}");
    for actor in [Actor::Owner, Actor::Admin] {
        assert!(authorize(&actor, &set("surveyor"), &facts, config()).is_err());
    }
    assert!(always_applied(&set("flywheel")));
}

/// A role sets its own display name and no one else's, as its picture.
#[test]
fn a_role_sets_only_its_own_name() {
    let facts = holding();
    let flywheel = Actor::Identity("role:flywheel".to_string());
    let set = |by: &str| command(&["role", "name", "Lantern", "--by", by]);
    assert_eq!(
        authorize(&flywheel, &set("flywheel"), &facts, config()),
        Ok(())
    );
    let refused = authorize(&flywheel, &set("surveyor"), &facts, config()).unwrap_err();
    assert!(refused.0.contains("another role's name"), "{refused}");
    for actor in [Actor::Owner, Actor::Admin] {
        assert!(authorize(&actor, &set("surveyor"), &facts, config()).is_err());
    }
    assert!(always_applied(&set("flywheel")));
}

/// `own role`: a role is refused another role's `lesson add` and
/// `commitment drop`, and admin is not.
#[test]
fn a_role_is_refused_another_roles_commitments_and_lessons() {
    let facts = holding();
    let flywheel = Actor::Identity("role:flywheel".to_string());
    let surveyor = Actor::Identity("role:surveyor".to_string());
    let lesson = |role: &str| {
        command(&[
            "lesson",
            "add",
            "--role",
            role,
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            "P-1",
            "--text",
            "x",
        ])
    };
    let refused = authorize(&flywheel, &lesson("surveyor"), &facts, config()).unwrap_err();
    assert!(refused.0.contains("another role"), "{refused}");
    assert_eq!(
        authorize(&flywheel, &lesson("flywheel"), &facts, config()),
        Ok(())
    );
    assert_eq!(
        authorize(&Actor::Admin, &lesson("surveyor"), &facts, config()),
        Ok(())
    );
    let drop = command(&["commitment", "drop", "C-1", "--why", "W"]);
    let refused = authorize(&flywheel, &drop, &facts, config()).unwrap_err();
    assert!(refused.0.contains("another role"), "{refused}");
    assert_eq!(authorize(&surveyor, &drop, &facts, config()), Ok(()));
    // A commitment that cannot be read refuses.
    let broken = Fixed {
        broken: true,
        ..holding()
    };
    assert!(authorize(&surveyor, &drop, &broken, config()).is_err());
}

#[test]
fn a_github_token_is_for_admin_workers_and_a_lane_on_its_own_repo() {
    let facts = holding();
    //                                                      oasfslwru
    row(&["gh-token", "--repo", "o/r"], &facts, "-y---yy--");
    row(&["gh-token", "--repo", "o/other"], &facts, "-y----y--");
    row(&["credential", "get"], &facts, "---------");
    assert!(always_applied(&command(&["gh-token", "--repo", "o/r"])));
    // A role's `yard gh` reports rows for the call log; no lane or worker may.
    row(&["gh", "--repo", "o/r"], &facts, "-yyyy----");
    assert!(always_applied(&command(&["gh", "--repo", "o/r"])));
    // Identities 6: turning review trust on is admin's alone.
    row(&["review", "trust-on"], &facts, "-y-------");
    assert!(always_applied(&command(&["review", "trust-on"])));
    let lane = Actor::Identity("lane:t-1".to_string());
    let worker = Actor::Identity("worker:mac".to_string());
    let review = Actor::Identity("worker:review".to_string());
    let config = config();
    let perms = |actor: &Actor| gh_token_permissions(actor, false, false, config);
    assert_eq!(
        perms(&lane),
        Some(serde_json::json!({ "contents": "read" }))
    );
    let conductor = perms(&worker).unwrap();
    assert_eq!(perms(&Actor::Admin).unwrap(), conductor);
    assert_eq!(conductor["contents"], "write");
    assert_eq!(conductor["statuses"], "read");
    assert!(conductor.get("workflows").is_none());
    assert!(conductor.get("administration").is_none());
    assert_eq!(
        perms(&review),
        Some(serde_json::json!({ "contents": "read" }))
    );
    assert_eq!(perms(&Actor::Identity("surveyor".to_string())), None);
}

/// `gh-token --read-only` narrows any actor's set to `contents` read and
/// never widens one: an actor with no token gets none (the review worker's
/// set is already `contents` read).
#[test]
fn a_read_only_token_is_contents_read_for_every_actor_that_gets_a_token() {
    let config = config();
    let read = Some(serde_json::json!({ "contents": "read" }));
    for actor in [
        Actor::Admin,
        Actor::Identity("lane:t-1".to_string()),
        Actor::Identity("worker:mac".to_string()),
        Actor::Identity("worker:review".to_string()),
        Actor::Identity("role:surveyor".to_string()),
    ] {
        assert_eq!(
            gh_token_permissions(&actor, false, true, config),
            read,
            "{actor:?}"
        );
        // `workflows` and `read_only` together are refused.
        assert_eq!(gh_token_permissions(&actor, true, true, config), None);
    }
    assert_eq!(
        gh_token_permissions(
            &Actor::Identity("surveyor".to_string()),
            false,
            true,
            config
        ),
        None
    );
}

/// The amendment of 2026-12-06: the review worker gets a token only
/// for a job it names that has a receipt for that repo.
#[test]
fn a_review_worker_gets_a_github_token_only_from_a_receipt() {
    let facts = Fixed {
        review: true,
        ..holding()
    };
    let job = "t-1-review-1-1";
    //                                                                 oasfslwru
    row(
        &["gh-token", "--repo", "o/r", "--job", job],
        &facts,
        "-y---yyy-",
    );
    row(
        &["gh-token", "--repo", "o/other", "--job", job],
        &facts,
        "-y----y--",
    );
    row(&["gh-token", "--repo", "o/r"], &facts, "-y---yy--");
    let other = "t-1-review-1-2";
    row(
        &["gh-token", "--repo", "o/r", "--job", other],
        &facts,
        "-y---yy--",
    );
}

/// D-161-1: `gh-token --workflows` gives the conductor's set plus
/// `workflows` to a holder of the grant and refuses everyone else;
/// without the flag nobody gets `workflows`.
#[test]
fn a_workflows_token_is_for_the_grant_holder_only() {
    let facts = holding();
    //                                                                     oasfslwru
    row(
        &["gh-token", "--repo", "o/r", "--workflows"],
        &facts,
        "---------",
    );
    let config = config();
    let switchyard = Actor::Identity("role:switchyard".to_string());
    let held = gh_token_permissions(&switchyard, true, false, config).unwrap();
    assert_eq!(held["workflows"], "write");
    assert_eq!(held["contents"], "write");
    assert!(held.get("administration").is_none());
    assert_eq!(
        gh_token_permissions(&switchyard, false, false, config),
        Some(
            serde_json::json!({"contents":"write", "pull_requests":"write", "issues":"write", "actions":"write", "checks":"read", "statuses":"read"})
        )
    );
    for actor in [
        Actor::Admin,
        Actor::Identity("role:surveyor".to_string()),
        Actor::Identity("lane:t-1".to_string()),
        Actor::Identity("worker:mac".to_string()),
    ] {
        assert_eq!(
            gh_token_permissions(&actor, true, false, config),
            None,
            "{actor:?}"
        );
        assert!(
            gh_token_permissions(&actor, false, false, config)
                .is_none_or(|set| set.get("workflows").is_none())
        );
    }
}

#[test]
fn rented_host_commands_are_chief_and_admin_only() {
    let mut config = config().clone();
    let mut chief = config.role("chief");
    chief.chief = true;
    config
        .roles
        .get_or_insert_default()
        .insert("chief".into(), chief);
    for args in [
        vec!["host", "rent", "box"],
        vec!["host", "sleep", "box"],
        vec!["host", "sleep", "box", "--now"],
        vec!["host", "delete", "box"],
        vec!["host", "list"],
    ] {
        let command = command(&args);
        assert!(always_applied(&command));
        for actor in [Actor::Admin, Actor::Identity("role:chief".into())] {
            assert!(
                authorize(&actor, &command, &holding(), &config).is_ok(),
                "{args:?}: {actor:?}"
            );
        }
        for actor in [
            Actor::Owner,
            Actor::Identity("role:surveyor".into()),
            Actor::Identity("lane:t-1".into()),
            Actor::Identity("worker:box".into()),
        ] {
            assert!(
                authorize(&actor, &command, &holding(), &config).is_err(),
                "{args:?}: {actor:?}"
            );
        }
    }
}

#[test]
fn only_admin_and_the_chief_change_a_deploy() {
    let mut config = config().clone();
    let mut chief = config.role("chief");
    chief.chief = true;
    config
        .roles
        .get_or_insert_default()
        .insert("chief".into(), chief);
    let asked = |identity: &str, verb: &str| {
        let actor = Actor::Identity(identity.to_string());
        authorize(&actor, &command(&["deploy", verb]), &holding(), &config)
    };
    for verb in ["start", "stop", "rollback"] {
        assert_eq!(asked("role:chief", verb), Ok(()), "{verb}");
        assert!(asked("role:surveyor", verb).is_err(), "{verb}");
    }
    assert_eq!(asked("role:surveyor", "status"), Ok(()));
}

#[test]
fn role_github_tokens_are_scoped_to_named_repos_and_the_chief() {
    let mut config = config().clone();
    let template = config.repos.values().next().unwrap().clone();
    config.repos.clear();
    let mut repo = template.clone();
    repo.role = Some("surveyor".into());
    repo.import.triage = Some("flywheel".into());
    repo.second_review = Some(crate::config::SecondReview {
        role: "switchyard".into(),
        paths: vec![],
        check_paths: vec![],
    });
    config.repos.insert("o/named".into(), repo);
    let mut other = template;
    other.role = None;
    other.import.triage = None;
    other.second_review = None;
    config.repos.insert("o/other".into(), other);
    let mut chief = config.role("chief");
    chief.chief = true;
    config
        .roles
        .get_or_insert_default()
        .insert("chief".into(), chief);
    let exact = serde_json::json!({"contents":"write", "pull_requests":"write", "issues":"write", "actions":"write", "checks":"read", "statuses":"read"});
    for role in ["surveyor", "flywheel", "switchyard"] {
        let actor = Actor::Identity(format!("role:{role}"));
        assert_eq!(
            authorize(
                &actor,
                &command(&["gh-token", "--repo", "o/named"]),
                &holding(),
                &config
            ),
            Ok(())
        );
        let error = authorize(
            &actor,
            &command(&["gh-token", "--repo", "o/other"]),
            &holding(),
            &config,
        )
        .unwrap_err();
        assert!(error.0.contains("o/other"));
        assert!(error.0.contains("without a token"), "{}", error.0);
        assert_eq!(
            authorize(
                &actor,
                &command(&["gh-token", "--repo", "o/other", "--read-only"]),
                &holding(),
                &config
            ),
            Ok(())
        );
        assert!(
            authorize(
                &actor,
                &command(&["gh-token", "--repo", "o/missing", "--read-only"]),
                &holding(),
                &config
            )
            .is_err()
        );
        assert_eq!(
            gh_token_permissions(&actor, false, false, &config),
            Some(exact.clone())
        );
        assert_eq!(
            gh_token_permissions(&actor, false, true, &config),
            Some(serde_json::json!({"contents":"read"}))
        );
    }
    let chief = Actor::Identity("role:chief".into());
    assert_eq!(
        authorize(
            &chief,
            &command(&["gh-token", "--repo", "o/other"]),
            &holding(),
            &config
        ),
        Ok(())
    );
    assert!(
        authorize(
            &chief,
            &command(&["gh-token", "--repo", "o/missing"]),
            &holding(),
            &config
        )
        .is_err()
    );
    let holder = Actor::Identity("role:switchyard".into());
    assert_eq!(
        authorize(
            &holder,
            &command(&["gh-token", "--repo", "o/named", "--workflows"]),
            &holding(),
            &config
        ),
        Ok(())
    );
    assert!(
        authorize(
            &holder,
            &command(&["gh-token", "--repo", "o/other", "--workflows"]),
            &holding(),
            &config
        )
        .is_err()
    );
    assert!(
        authorize(
            &chief,
            &command(&["gh-token", "--repo", "o/other", "--workflows"]),
            &holding(),
            &config
        )
        .is_err()
    );
}

#[test]
fn rotate_is_for_whoever_carries_a_token_but_not_for_no_one() {
    let rotate = command(&["token", "rotate"]);
    let lane = Actor::Identity("lane:t-1".to_string());
    assert_eq!(authorize(&lane, &rotate, &holding(), config()), Ok(()));
    assert!(authorize(&Actor::Uid(501), &rotate, &holding(), config()).is_err());
}

/// t-837: a role, the owner and admin upload a post's file; a lane is
/// still refused, whatever name its upload claims.
#[test]
fn a_lane_is_refused_an_upload() {
    row(
        &["file", "begin", "--name", "a.png", "--size", "3"],
        &holding(),
        "yyyyy----",
    );
    row(
        &[
            "file",
            "begin",
            "--name",
            "a.png",
            "--size",
            "3",
            "--by",
            "coordinator",
        ],
        &holding(),
        "yyyyy----",
    );
}

/// A role, admin or console owner edits; lanes and workers cannot.
#[test]
fn a_role_or_admin_edits_a_ticket_and_a_lane_does_not() {
    let facts = holding();
    row(
        &["ticket", "edit", "t-1", "--at", "1", "--title", "T"],
        &facts,
        "yyyyy----",
    );
    row(
        &["ticket", "edit", "t-1", "--at", "1", "--body-file", "-"],
        &facts,
        "yyyyy----",
    );
}

#[test]
fn a_lane_acts_only_on_its_own_ticket() {
    let facts = holding();
    row(&["run", "t-2"], &facts, "-yyyy-y--");
    row(&["unpark", "t-2"], &facts, "yyyyy----");
}

#[test]
fn only_a_role_or_admin_unparks_with_a_note() {
    let facts = Fixed {
        park: Some(ParkReason::JobFailed),
        holder: Some("run@mac"),
        ..Fixed::default()
    };
    row(&["unpark", "t-1"], &facts, "yyyyyy---");
    row(&["unpark", "t-1", "--note", "go on"], &facts, "-yyyy----");
    row(&["unpark", "t-1", "--note-file", "-"], &facts, "-yyyy----");
    // The CI job that proves a fix, or its waiver, is a role's call too,
    // with a ruling or without one.
    let ci_job = [
        "unpark",
        "t-1",
        "--ruling",
        "add it",
        "--ci-job",
        "check-macos",
    ];
    row(&ci_job, &facts, "-yyyy----");
    row(
        &["unpark", "t-1", "--ci-job", "check-macos"],
        &facts,
        "-yyyy----",
    );
    row(&["unpark", "t-1", "--waive-proof"], &facts, "-yyyy----");
    // models.md section 3: a lane never moves its ticket to a model.
    row(&["unpark", "t-1", "--model", "m"], &facts, "yyyyy----");
    // A recheck says the host failed the check: the owner or a role
    // may, the lane whose check it is may not.
    row(&["unpark", "t-1", "--recheck"], &facts, "yyyyy----");
    row(
        &["unpark", "t-1", "--recheck", "--note", "go on"],
        &facts,
        "-yyyy----",
    );
}

/// Identities 18: an override is a role's, never a lane's, a worker's
/// or the console owner's, whatever the park.
#[test]
fn only_a_role_or_admin_overrides_a_refusal() {
    let facts = Fixed {
        park: Some(ParkReason::Denied),
        holder: Some("run@mac"),
        ..Fixed::default()
    };
    let retry = ["unpark", "t-1", "--override", "--decision", "D-1-1"];
    row(&retry, &facts, "-yyyy----");
    let ran = [
        "unpark",
        "t-1",
        "--override",
        "--decision",
        "D-1-1",
        "--ran",
    ];
    row(&ran, &facts, "-yyyy----");
}

#[test]
fn a_lane_unparks_only_the_parks_that_are_not_brakes() {
    let lane = Actor::Identity("lane:t-1".to_string());
    let unpark = command(&["unpark", "t-1"]);
    let with = |park| Fixed {
        park,
        ..Fixed::default()
    };
    for reason in LANE_UNPARKS {
        assert_eq!(
            authorize(&lane, &unpark, &with(Some(reason)), config()),
            Ok(())
        );
    }
    for reason in [
        ParkReason::RoundLimit,
        ParkReason::FindingStuck,
        ParkReason::Questions,
        ParkReason::Question,
        ParkReason::Surveyor,
        ParkReason::CiMissing,
        ParkReason::PrClosed,
        ParkReason::NoProgress,
        ParkReason::SpecGap,
    ] {
        let refused = authorize(&lane, &unpark, &with(Some(reason)), config());
        assert!(refused.is_err(), "{reason:?}");
    }
    // No park at the end of the record: a spend stop, or nothing to lift.
    assert!(authorize(&lane, &unpark, &with(None), config()).is_err());
}

#[test]
fn a_worker_acts_only_on_tickets_its_host_holds() {
    let worker = Actor::Identity("worker:mac".to_string());
    let run = command(&["run", "t-1"]);
    let close = command(&["ticket", "close", "t-1", "--note", "split"]);
    let facts = |holder, merged| Fixed {
        holder,
        merged,
        ..Fixed::default()
    };
    assert_eq!(
        authorize(&worker, &run, &facts(Some("run@mac"), false), config()),
        Ok(())
    );
    assert!(authorize(&worker, &run, &facts(Some("run@box"), false), config()).is_err());
    assert!(authorize(&worker, &run, &facts(None, false), config()).is_err());
    // Close: held, and after the merge only.
    assert_eq!(
        authorize(&worker, &close, &facts(Some("run@mac"), true), config()),
        Ok(())
    );
    assert!(authorize(&worker, &close, &facts(Some("run@mac"), false), config()).is_err());
    assert!(authorize(&worker, &close, &facts(Some("run@box"), true), config()).is_err());
}

#[test]
fn a_worker_files_no_ticket_through_the_command() {
    let worker = Actor::Identity("worker:mac".to_string());
    let new = [
        "ticket",
        "new",
        "--repo",
        "o/r",
        "--summary",
        "S",
        "--title",
        "T",
    ];
    for extra in [
        &[][..],
        &["--kind", "bug"],
        &["--kind", "task"],
        &["--kind", "sweep"],
        &["--kind", "bug", "--tier", "small"],
        &["--kind", "bug", "--internal"],
        &["--kind", "bug", "--github-issue", "7"],
        &["--kind", "bug", "--blocked-by", "t-2"],
    ] {
        let args: Vec<&str> = new.iter().chain(extra).copied().collect();
        let refused = authorize(&worker, &command(&args), &holding(), config());
        assert!(refused.is_err(), "{extra:?}");
        // A lane files any of them.
        let lane = Actor::Identity("lane:t-1".to_string());
        assert_eq!(
            authorize(&lane, &command(&args), &holding(), config()),
            Ok(())
        );
    }
}

#[test]
fn a_holder_is_named_only_by_admin() {
    let facts = holding();
    for holder in ["lane-a", "run@mac"] {
        row(
            &["claim", "t-1", "--holder", holder, "--lease-secs", "60"],
            &facts,
            "-y-------",
        );
    }
    // A worker's holder is its own host's; nobody else gets one.
    let name = |name: &str| claim_holder(&Actor::Identity(name.to_string()));
    assert_eq!(name("worker:mac").as_deref(), Some("run@mac"));
    for other in ["worker:review", "lane:t-1", "role:flywheel"] {
        assert_eq!(name(other), None);
    }
    assert_eq!(claim_holder(&Actor::Admin), None);
    row(&["run", "t-1", "--holder", "run@mac"], &facts, "-y-------");
}

#[test]
fn a_fact_that_cannot_be_read_refuses() {
    let broken = Fixed {
        broken: true,
        ..holding()
    };
    let lane = Actor::Identity("lane:t-1".to_string());
    let worker = Actor::Identity("worker:mac".to_string());
    assert!(authorize(&lane, &command(&["unpark", "t-1"]), &broken, config()).is_err());
    assert!(authorize(&worker, &command(&["run", "t-1"]), &broken, config()).is_err());
    // A row that needs no fact reads none.
    assert_eq!(
        authorize(&Actor::Admin, &command(&["run", "t-1"]), &broken, config()),
        Ok(())
    );
}

#[test]
fn an_identity_no_column_covers_is_refused() {
    // A bare role name is no column, and nor is a role the config lacks.
    for name in ["lane:nonsense", "nobody", "surveyor", "role:coordinator"] {
        let actor = Actor::Identity(name.to_string());
        assert!(authorize(&actor, &command(&["status"]), &holding(), config()).is_err());
    }
}

/// The example config with `table` added.
fn config_with(table: &str) -> Config {
    let text = crate::config::testing::full("yard.db") + table;
    crate::config::testing::parse(&text, std::path::Path::new("")).unwrap()
}

/// What `actor` may do of each row a grant used to name, as `y` and `-`,
/// in the order close, tier, block, unblock, run, pause, resume, settle,
/// caps, job stop.
fn role_rows(actor: &str, config: &Config) -> String {
    let actor = Actor::Identity(actor.to_string());
    [
        &["ticket", "close", "t-1", "--note", "split"][..],
        &["ticket", "tier", "t-1", "deep"],
        &["ticket", "block", "t-1", "--by", "t-2"],
        &["ticket", "unblock", "t-1", "--by", "t-2"],
        &["run", "t-1"],
        &["pause"],
        &["resume", "--why", "W"],
        &["settle", "t-1", "3", "--text", "R"],
        &["caps", "--host", "lane-host", "--builds", "9"],
        &["job", "stop", "t-1", "--why", "W"],
    ]
    .iter()
    .map(
        |args| match authorize(&actor, &command(args), &holding(), config) {
            Ok(()) => 'y',
            Err(_) => '-',
        },
    )
    .collect()
}

#[test]
fn a_role_named_only_in_the_config_holds_every_role_command() {
    let config = config_with("\n[roles.coordinator]\n");
    let coordinator = Actor::Identity("role:coordinator".to_string());
    for args in [
        &["status"][..],
        &["ack", "t-1"],
        &["answer", "t-1", "--text", "A"],
        &[
            "post", "--from", "x", "--to", "all", "--kind", "post", "--text", "T",
        ],
    ] {
        assert_eq!(
            authorize(&coordinator, &command(args), &holding(), &config),
            Ok(()),
            "{args:?}"
        );
    }
    //                                                     ctbbrprscj
    assert_eq!(role_rows("role:coordinator", &config), "yyyyyyyyyy");
    // A name with no table is no role, and holds none of it.
    assert_eq!(role_rows("role:stranger", &config), "----------");
}

#[test]
fn every_built_in_role_holds_every_role_command_whatever_the_grants() {
    for config in [
        config().clone(),
        config_with("\n[roles.coordinator]\n"),
        config_with(
            "\n[roles]\nstandup_chair = \"flywheel\"\n\n[roles.flywheel]\nmay = [\"workflows\"]\n\n[roles.switchyard]\nmay_not = [\"workflows\"]\n",
        ),
    ] {
        for role in ["role:surveyor", "role:flywheel", "role:switchyard"] {
            assert_eq!(role_rows(role, &config), "yyyyyyyyyy", "{role}");
        }
    }
}

#[test]
fn a_role_is_still_refused_the_owners_and_admins_commands() {
    let facts = holding();
    row(&["token", "list"], &facts, "-y-------");
    row(&["token", "revoke", "--all"], &facts, "-y-------");
    row(
        &["token", "issue", "--identity", "surveyor"],
        &facts,
        "-y-------",
    );
    row(
        &["owner", "enroll", "--label", "phone"],
        &facts,
        "-y-------",
    );
    row(&["owner", "revoke", "1"], &facts, "-y-------");
}

#[test]
fn the_store_answers_from_the_claim_and_the_record() {
    use crate::conductor::{ParkReport, Step};
    use crate::ports::clock::fake::FakeClock;
    use crate::store::NewTicket;
    use crate::types::{Tier, Timestamp};
    use std::sync::Arc;
    use std::time::Duration;

    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::in_memory(clock.clone()).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "o/r".to_string(),
            title: "T".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: true,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        })
        .unwrap()
        .id;
    assert_eq!(Facts::holder(&store, ticket).unwrap(), None);
    assert_eq!(store.last_park(ticket).unwrap(), None);
    assert!(!store.merged(ticket).unwrap());

    store
        .claim(ticket, "run@mac", Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        Facts::holder(&store, ticket).unwrap().as_deref(),
        Some("run@mac")
    );
    let park = Event::Parked(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::CiFailed,
        seen: String::new(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(ticket, &name, &payload).unwrap();
    assert_eq!(store.last_park(ticket).unwrap(), Some(ParkReason::CiFailed));
    // An unpark after the park: the park is no longer the last record.
    store
        .append_event(ticket, crate::dispatcher::UNPARKED, &serde_json::json!({}))
        .unwrap();
    assert_eq!(store.last_park(ticket).unwrap(), None);
    // An unreadable merge is not a receipt, but it must not hide an older
    // valid merge from the authorization check.
    store
        .append_event(ticket, "merge.done", &serde_json::json!({}))
        .unwrap();
    assert!(!store.merged(ticket).unwrap());
    store
        .append_event(
            ticket,
            "merge.done",
            &serde_json::json!({"pr": 1, "commit": "abc"}),
        )
        .unwrap();
    store
        .append_event(ticket, "merge.done", &serde_json::json!({}))
        .unwrap();
    assert!(store.merged(ticket).unwrap());
    // The lease runs out: nobody holds the ticket.
    clock.advance(Duration::from_secs(61));
    assert_eq!(Facts::holder(&store, ticket).unwrap(), None);
}

/// A verify's brief and its token agree: the ending brief every model job
/// gets offers `yard slot run`, so the reviewer token must permit it.
#[test]
fn a_verify_brief_offers_slot_run_only_when_the_token_permits_it() {
    let offered = include_str!("../../../briefs/ending.md").contains("yard slot run");
    let slot = command(&["slot", "run", "--job", "t-530-verify-1", "--", "true"]);
    let reviewer = Actor::Identity("reviewer:t-530".to_string());
    let permitted = authorize(&reviewer, &slot, &holding(), config()).is_ok();
    assert!(
        !offered || permitted,
        "the brief offers `yard slot run` but the reviewer token refuses it"
    );
}

/// Anyone reads a shelf; only a role, the owner or admin changes one. Its
/// rows hold under every `enforce` value.
#[test]
fn only_a_role_the_owner_or_admin_changes_a_shelf_and_anyone_reads_it() {
    let facts = holding();
    //                         oasfslwru
    row(&["shelf", "ls", "kiln"], &facts, "yyyyyyyy-");
    for args in [
        &["shelf", "put", "kiln", "--ticket", "t-1"][..],
        &[
            "shelf",
            "put",
            "--general",
            "--url",
            "https://x.io",
            "--title",
            "X",
        ][..],
        &["shelf", "pin", "3"][..],
        &["shelf", "unpin", "3"][..],
        &["shelf", "rm", "3"][..],
    ] {
        row(args, &facts, "yyyyy----");
        assert!(always_applied(&command(args)), "{args:?}");
    }
    assert!(always_applied(&command(&["shelf", "ls", "kiln"])));
}

/// A role or admin writes a standing report; the command holds it to the
/// repo's report owner. Its row holds under every `enforce` value.
#[test]
fn only_a_role_or_admin_writes_a_standing_report() {
    let args = &[
        "report", "write", "--repo", "a/b", "--file", "-", "--from", "flywheel",
    ][..];
    row(args, &holding(), "-yyyy----");
    assert!(always_applied(&command(args)));
}

/// A `--slot` helper job's token (t-1224) runs `yard slot run` and reads,
/// and makes no write: no ticket, post or claim.
#[test]
fn a_slot_helper_token_runs_builds_and_reads_and_writes_nothing() {
    let helper = Actor::Identity("helper:t-0-helper-1-2".to_string());
    let may = |args: &[&str]| authorize(&helper, &command(args), &holding(), config()).is_ok();
    assert!(may(&[
        "slot",
        "run",
        "--job",
        "t-0-helper-1-2",
        "--",
        "true"
    ]));
    for args in [
        &["ticket", "show", "t-1"][..],
        &["ticket", "template"][..],
        &["ticket", "ready"][..],
        &["milestone", "list"][..],
        &["lesson", "list"][..],
        &["card", "check", "card.json"][..],
        &["flake", "list"][..],
        &["role", "mark", "--list"][..],
    ] {
        assert!(may(args), "helper may read {args:?}");
    }
    for args in [
        &["read", "--id", "1"][..],
        &["wait", "--for", "x", "--after", "0"][..],
        &["session", "list"][..],
        &["session", "show", "3", "--kind", "tool"][..],
        &["session", "search", "flake"][..],
        &["search", "flake"][..],
        &["query", "SELECT 1"][..],
        &["page", "check", "-"][..],
        &["journal", "list"][..],
        &["journal", "show", "J-1"][..],
        &["ledger", "list"][..],
        &["activation", "list"][..],
        &[
            "activation",
            "brief",
            "--role",
            "surveyor",
            "--subject",
            "improve",
        ][..],
        &["activation", "show", "1"][..],
        &["activation", "cost", "--days", "1"][..],
        &["file", "read", "1", "--offset", "0", "--length", "1"][..],
        &["job", "wait", "7"][..],
        &["job", "output", "7"][..],
        &["owner", "list"][..],
        &["pipeline", "check", "p.toml"][..],
        &["topic", "list", "--between", "roles"][..],
        &["job", "show", "7"][..],
        &["file", "get", "1", "--out", "file"][..],
        &["token", "list"][..],
        &["export", "--topic", "1"][..],
    ] {
        assert!(!may(args), "helper must be refused {args:?}");
    }
    for args in [
        &[
            "ticket",
            "new",
            "--repo",
            "o/r",
            "--title",
            "T",
            "--summary",
            "S",
        ][..],
        &[
            "post", "--from", "x", "--to", "all", "--kind", "post", "--text", "T",
        ][..],
        &["activation", "restored", "--shown-seq", "1"][..],
        &["file", "rm", "1"][..],
        &["claim", "t-1", "--lease-secs", "60"][..],
    ] {
        let refused = authorize(&helper, &command(args), &holding(), config());
        assert!(refused.is_err(), "{args:?}");
        assert!(refused.unwrap_err().0.contains(HELPER_ONLY), "{args:?}");
    }
}

/// Anyone reads an entry; a role writes one in `all`, in its own scope and
/// in its repo's, the owner and admin in any (roles.md, section 2d). Its
/// rows hold under every `enforce` value.
#[test]
fn an_entry_is_written_by_its_scopes_role_or_the_owner_and_read_by_anyone() {
    let facts = holding();
    for args in [
        &["entry", "show", "all", "x"][..],
        &["entry", "list"][..],
        &["entry", "list", "surveyor", "--all"][..],
        &["entry", "history", "all", "x"][..],
    ] {
        //                 oasfslwru
        row(args, &facts, "yyyyyyyy-");
        assert!(always_applied(&command(args)), "{args:?}");
    }
    let set = |scope: &str| ["entry", "set", scope, "x", "--text", "t"].map(str::to_string);
    let end = |scope: &str| ["entry", "end", scope, "x", "--why", "w"].map(str::to_string);
    for (scope, allowed) in [
        //                     oasfslwru
        ("all", "yyyyy----"),
        ("surveyor", "yyy------"),
        // flywheel is example/widgets's role.
        ("example/widgets", "yy-y-----"),
    ] {
        for args in [set(scope).to_vec(), end(scope).to_vec()] {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            row(&args, &facts, allowed);
            assert!(always_applied(&command(&args)), "{args:?}");
        }
    }
}

#[test]
fn post_edits_are_author_writes_under_every_enforcement_mode() {
    let args = [
        "edit", "1", "--at", "1", "--by", "surveyor", "--text", "changed",
    ];
    row(&args, &Fixed::default(), "yyyyy----");
    assert!(always_applied(&command(&args)));
}

/// identities.md, `backup now` and `state rebuild`: admin and the chief's
/// role, under every `enforce` value.
#[test]
fn only_admin_and_the_chiefs_role_back_the_store_up_or_rebuild_its_state() {
    let mut config = config().clone();
    let mut chief = config.role("chief");
    chief.chief = true;
    config
        .roles
        .get_or_insert_default()
        .insert("chief".into(), chief);
    for args in [&["backup", "now"][..], &["state", "rebuild", "--all"]] {
        let command = command(args);
        assert!(always_applied(&command));
        for actor in [Actor::Admin, Actor::Identity("role:chief".into())] {
            assert_eq!(authorize(&actor, &command, &holding(), &config), Ok(()));
        }
        for identity in ["role:surveyor", "lane:t-1", "worker:mac"] {
            let actor = Actor::Identity(identity.into());
            assert!(
                authorize(&actor, &command, &holding(), &config).is_err(),
                "{identity}"
            );
        }
    }
    // The check only reads: any role, and no job.
    let check = command(&["state", "check"]);
    let surveyor = Actor::Identity("role:surveyor".into());
    assert_eq!(authorize(&surveyor, &check, &holding(), &config), Ok(()));
    let lane = Actor::Identity("lane:t-1".into());
    assert!(authorize(&lane, &check, &holding(), &config).is_err());
}

#[test]
fn a_repo_is_looked_at_by_admin_the_chief_and_its_own_role() {
    // The refusals below hold under every `enforce` value.
    assert!(always_applied(&command(&[
        "repo",
        "look",
        "example/widgets"
    ])));
    // Columns: owner admin surveyor flywheel switchyard lane worker review uid.
    row(
        &["repo", "look", "example/widgets"],
        &Fixed::default(),
        "-y-y-----",
    );
    // A repo yard does not serve has no role of its own.
    row(
        &["repo", "look", "example/other"],
        &Fixed::default(),
        "-y-------",
    );
    let text = crate::config::testing::full("yard.db")
        .replace("[roles.surveyor]", "[roles.surveyor]\nchief = true");
    let config = Config::parse(&text, std::path::Path::new("")).unwrap();
    let chief = Actor::Identity("role:surveyor".to_string());
    let look = command(&["repo", "look", "example/other"]);
    assert!(authorize(&chief, &look, &Fixed::default(), &config).is_ok());
}
