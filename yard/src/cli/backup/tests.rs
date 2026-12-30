use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::store::{
    DecisionKind, NewPost, NewToken, PostKind, compress_copy, gzip_copy, testing::new_ticket,
};
use crate::testing::TempDir;

/// A live store at `<dir>/live.db` holding ticket `t`, a token for each of
/// flywheel and surveyor, and one journal line of each role.
struct Live {
    dir: TempDir,
    flywheel: String,
    surveyor: String,
    ticket: crate::types::TicketId,
    post: i64,
}

fn token(store: &Store, role: &str) -> String {
    let token = actor::generate(actor::Kind::Role).unwrap();
    let new = NewToken {
        identity: format!("role:{role}"),
        hash: actor::hash(&token),
        scope: json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.issue_token(&new, "admin").unwrap();
    token
}

/// Write `text` to `role`'s journal from a running activation of it.
fn journal_line(database: &Path, role: &str, text: &str) {
    let activation: i64 = rusqlite::Connection::open(database)
        .unwrap()
        .query_row(
            "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at)
             VALUES (?1, 'due', '1', NULL, 'running', 0) RETURNING id",
            [role],
            |row| row.get(0),
        )
        .unwrap();
    Store::open(database, Arc::new(SystemClock))
        .unwrap()
        .with_activation(activation, role)
        .add_journal(text, None)
        .unwrap();
}

fn live(name: &str) -> Live {
    let dir = TempDir::new("cli-backup", name);
    let database = dir.join("live.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    let flywheel = token(&store, "flywheel");
    let surveyor = token(&store, "surveyor");
    let ticket = store.new_ticket(&new_ticket("read me", &[])).unwrap().id;
    store
        .record_decision(
            ticket,
            DecisionKind::Role,
            "keep it small",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap();
    let post = store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "a note for flywheel".to_string(),
        })
        .unwrap()
        .id;
    drop(store);
    journal_line(&database, "flywheel", "flywheel's own line");
    journal_line(&database, "surveyor", "surveyor's own line");
    Live {
        dir,
        flywheel,
        surveyor,
        ticket,
        post,
    }
}

impl Live {
    /// A `VACUUM INTO` copy of the live store at `<dir>/backups/<name>`,
    /// compressed as yardd does when `name` ends `.db.zst`, or as builds
    /// before it did when `name` ends `.db.gz`.
    fn copy(&self, name: &str) -> PathBuf {
        let backups = self.dir.join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        let store = Store::open(&self.dir.join("live.db"), Arc::new(SystemClock)).unwrap();
        let path = backups.join(name);
        if name.ends_with(".db") {
            store.backup_into(&path).unwrap();
            return path;
        }
        let plain = &name[..name.rfind('.').unwrap()];
        let partial = backups.join(format!("{plain}.partial"));
        store.backup_into(&partial).unwrap();
        let packed = match name.ends_with(".zst") {
            true => compress_copy(&partial),
            false => gzip_copy(&partial),
        };
        assert_eq!(packed.unwrap(), path);
        path
    }

    /// A scratch root for gunzipped copies, empty.
    fn scratch(&self) -> PathBuf {
        let root = self.dir.join("scratch");
        std::fs::create_dir_all(&root).unwrap();
        root
    }
}

fn cli(args: &[&str]) -> Cli {
    Cli::try_parse_from(std::iter::once("yard").chain(args.iter().copied())).unwrap()
}

/// Run `args` over the copy as the caller holding `token`, gunzipping
/// under `scratch`.
fn over(
    copy: &Path,
    token: Option<&str>,
    scratch: &Path,
    args: &[&str],
) -> Result<Output, CliError> {
    let mut all = vec!["--backup", copy.to_str().unwrap()];
    all.extend_from_slice(args);
    let token = token.map(str::to_string);
    super::run(
        &cli(&all),
        copy,
        &|name| (name == "YARD_TOKEN").then(|| token.clone()).flatten(),
        scratch,
    )
}

fn entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn a_write_over_a_copy_is_refused_naming_backup_and_the_copy_is_unchanged() {
    let live = live("write");
    let copy = live.copy("yard-1000.db");
    let before = std::fs::read(&copy).unwrap();
    let modified = std::fs::metadata(&copy).unwrap().modified().unwrap();
    let ticket = live.ticket.to_string();
    let writes: [&[&str]; 4] = [
        &[
            "post", "--from", "flywheel", "--ask", "surveyor", "--kind", "post", "--text", "hi",
        ],
        &["ticket", "close", &ticket, "--note", "done here"],
        &["journal", "add", "--text", "a line"],
        &["ticket", "mark", &ticket, "run"],
    ];
    for write in writes {
        let parsed = Cli::try_parse_from(
            ["yard", "--backup", copy.to_str().unwrap()]
                .iter()
                .chain(write),
        )
        .unwrap_or_else(|error| panic!("{write:?}: {error}"));
        let token = live.flywheel.clone();
        let error = crate::cli::run_in(&parsed, &|name| {
            (name == "YARD_TOKEN").then(|| token.clone())
        })
        .unwrap_err();
        assert!(
            matches!(&error, CliError::Usage(why) if why.starts_with("--backup runs only the reads")),
            "{write:?}: {error}"
        );
    }
    assert_eq!(std::fs::read(&copy).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&copy).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(
        entries(copy.parent().unwrap()),
        vec!["yard-1000.db".to_string()],
        "no -wal, -shm or journal file beside the copy"
    );
}

#[test]
fn backup_and_direct_together_are_refused() {
    let live = live("direct");
    let copy = live.copy("yard-1000.db");
    let parsed = cli(&[
        "--backup",
        copy.to_str().unwrap(),
        "--direct",
        "ticket",
        "list",
    ]);
    let error = crate::cli::run_in(&parsed, &|_| None).unwrap_err();
    assert!(error.to_string().contains("--backup"), "{error}");
}

#[test]
fn ticket_reads_over_a_plain_copy_start_with_the_copys_line() {
    let live = live("plain");
    let copy = live.copy("yard-1766232000000.db");
    let before = std::fs::read(&copy).unwrap();
    let scratch = live.scratch();
    let ticket = live.ticket.to_string();
    let header = format!(
        "backup: {}, taken {}",
        copy.display(),
        crate::store::shown_at(Timestamp(1_766_232_000_000))
    );
    let shown = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["ticket", "show", &ticket],
    )
    .unwrap();
    let mut lines = shown.text.lines();
    assert_eq!(lines.next(), Some(header.as_str()));
    assert!(shown.text.contains("read me"), "{}", shown.text);
    assert_eq!(
        shown.value["backup"]["taken_at"],
        json!(1_766_232_000_000_i64)
    );
    assert_eq!(shown.value["value"]["title"], json!("read me"));
    let listed = over(&copy, Some(&live.flywheel), &scratch, &["ticket", "list"]).unwrap();
    assert_eq!(listed.text.lines().next(), Some(header.as_str()));
    assert!(listed.text.contains("read me"), "{}", listed.text);
    assert_eq!(std::fs::read(&copy).unwrap(), before);
    assert!(
        entries(&scratch).is_empty(),
        "a plain copy is read in place"
    );
}

#[test]
fn a_compressed_copy_is_read_from_a_private_file_removed_after_success_and_error() {
    for ending in ["db.zst", "db.gz"] {
        compressed_copy_is_read(ending);
    }
}

fn compressed_copy_is_read(ending: &str) {
    let live = live(ending);
    let copy = live.copy(&format!("yard-1766232000000.{ending}"));
    let scratch = live.scratch();
    let ticket = live.ticket.to_string();
    let shown = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["ticket", "show", &ticket],
    )
    .unwrap();
    assert!(
        shown
            .text
            .starts_with(&format!("backup: {}, taken ", copy.display())),
        "{}",
        shown.text
    );
    assert!(entries(&scratch).is_empty(), "{:?}", entries(&scratch));
    let refused = over(&copy, Some("not-a-token"), &scratch, &["ticket", "list"]);
    assert!(refused.is_err());
    assert!(entries(&scratch).is_empty(), "{:?}", entries(&scratch));

    let (held, file) = unpack(&copy, &scratch).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    assert_eq!(mode(&file), 0o600);
    drop(held);
    assert!(entries(&scratch).is_empty());
}

#[test]
fn a_directory_means_its_newest_copy_hourly_or_before_a_migration() {
    let live = live("newest");
    // 2026-12-20T12:00:00Z.
    let hourly = live.copy("yard-1797768000000.db.gz");
    // 2026-12-20T13:00:00Z, an hour after the hourly copy.
    let before = live.copy("yard-before-0000_baseline-20261220T130000Z.db.zst");
    let dir = hourly.parent().unwrap();
    for partial in ["db.gz.partial", "db.zst.partial"] {
        std::fs::write(dir.join(format!("yard-1999999999999.{partial}")), b"half").unwrap();
    }
    std::fs::write(dir.join("notes.txt"), b"not a copy").unwrap();
    assert_eq!(
        pick(dir).unwrap(),
        Copy {
            path: before.clone(),
            taken: Timestamp(1_797_771_600_000),
        }
    );
    let later = live.copy("yard-1797775200000.db");
    assert_eq!(pick(dir).unwrap().path, later);
    let scratch = live.scratch();
    let listed = over(dir, Some(&live.flywheel), &scratch, &["ticket", "list"]).unwrap();
    assert!(
        listed
            .text
            .starts_with(&format!("backup: {}, taken ", later.display())),
        "{}",
        listed.text
    );
    let newest = live.copy("yard-1797778800000.db.zst");
    assert_eq!(pick(dir).unwrap().path, newest);
    let listed = over(dir, Some(&live.flywheel), &scratch, &["ticket", "list"]).unwrap();
    assert!(listed.text.contains("read me"), "{}", listed.text);
    let empty = live.dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(pick(&empty).unwrap_err().to_string().contains("no copy"));
}

#[test]
fn a_token_not_in_the_copy_or_no_token_is_refused() {
    let live = live("token");
    let copy = live.copy("yard-1000.db");
    let scratch = live.scratch();
    let unknown = over(
        &copy,
        Some("yard_role_unknown"),
        &scratch,
        &["ticket", "list"],
    )
    .unwrap_err()
    .to_string();
    assert!(
        unknown.contains("not a live role token in this copy"),
        "{unknown}"
    );
    let none = over(&copy, None, &scratch, &["ticket", "list"])
        .unwrap_err()
        .to_string();
    assert!(none.contains("--backup needs your token"), "{none}");
    // A token issued after the copy was taken is not in it.
    let store = Store::open(&live.dir.join("live.db"), Arc::new(SystemClock)).unwrap();
    let newer = token(&store, "flywheel");
    assert!(over(&copy, Some(&newer), &scratch, &["ticket", "list"]).is_err());
}

#[test]
fn a_role_reads_only_its_own_journal_over_a_copy() {
    let live = live("journal");
    let copy = live.copy("yard-1000.db.gz");
    let scratch = live.scratch();
    let mine = over(&copy, Some(&live.flywheel), &scratch, &["journal", "list"]).unwrap();
    assert!(mine.text.contains("flywheel's own line"), "{}", mine.text);
    assert!(!mine.text.contains("surveyor's own line"), "{}", mine.text);
    let theirs = over(&copy, Some(&live.surveyor), &scratch, &["journal", "list"]).unwrap();
    assert!(
        theirs.text.contains("surveyor's own line"),
        "{}",
        theirs.text
    );
    assert!(
        !theirs.text.contains("flywheel's own line"),
        "{}",
        theirs.text
    );
    let other = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["journal", "list", "--role", "surveyor"],
    );
    assert!(other.is_err());
}

#[test]
fn decision_reads_run_over_a_read_only_copy() {
    let live = live("decisions");
    let copy = live.copy("yard-1000.db");
    let before = std::fs::read(&copy).unwrap();
    let scratch = live.scratch();
    let ticket = live.ticket.to_string();
    let read = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["read", "--decisions", "--ticket", &ticket],
    )
    .unwrap();
    assert!(read.text.contains("keep it small"), "{}", read.text);
    let by = over(
        &copy,
        Some(&live.surveyor),
        &scratch,
        &["read", "--decisions", "--by", "flywheel"],
    )
    .unwrap();
    assert!(by.text.contains("keep it small"), "{}", by.text);
    assert_eq!(std::fs::read(&copy).unwrap(), before);
}

/// `read --decisions --owner [--all]` runs over a copy: the rulings in the
/// copy are listed, the copy is not written, and the caller's token is
/// still resolved against the copy's own tokens (D-1205-2).
#[test]
fn owner_rulings_are_read_over_a_read_only_copy() {
    let live = live("owner-rulings");
    let store = Store::open(&live.dir.join("live.db"), Arc::new(SystemClock)).unwrap();
    let said = |text: &str, said_at: i64| {
        store
            .record_owner_said(&crate::store::OwnerSaid {
                ticket: Some(live.ticket),
                topic: None,
                text,
                recorded_by: "surveyor",
                said_at: Timestamp(said_at),
            })
            .unwrap()
            .name()
    };
    let old = said("Ship it.", 1);
    let current = said("Hold off.\nWait for CI.", 2);
    drop(store);
    let copy = live.copy("yard-1000.db");
    let before = std::fs::read(&copy).unwrap();
    let scratch = live.scratch();

    let read = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["read", "--decisions", "--owner"],
    )
    .unwrap();
    assert!(read.text.starts_with("backup: "), "{}", read.text);
    assert!(read.text.contains(&current), "{}", read.text);
    assert!(
        read.text.contains("Hold off.\\nWait for CI."),
        "{}",
        read.text
    );
    assert!(!read.text.contains(&old), "{}", read.text);

    let all = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["read", "--decisions", "--owner", "--all", "--json"],
    )
    .unwrap();
    let rulings = all.value["value"].as_array().unwrap();
    assert_eq!(rulings.len(), 2, "{rulings:?}");
    assert_eq!(rulings[0]["id"], json!(current));
    assert_eq!(rulings[1]["id"], json!(old));
    assert_eq!(rulings[1]["state"], json!("replaced"));
    assert_eq!(rulings[1]["replaced_by"], json!(current));

    // A token the copy does not hold reads nothing, and the copy is unchanged.
    let refused = over(
        &copy,
        Some("not-a-token"),
        &scratch,
        &["read", "--decisions", "--owner"],
    );
    assert!(refused.is_err());
    assert_eq!(std::fs::read(&copy).unwrap(), before);
}

#[test]
fn board_reads_with_posts_run_over_a_read_only_copy_without_recording_pickups() {
    let live = live("posts");
    let copy = live.copy("yard-1000.db");
    let before = std::fs::read(&copy).unwrap();
    let scratch = live.scratch();
    let id = live.post.to_string();
    for args in [
        vec!["read", "--id", id.as_str()],
        vec!["read", "--topic", id.as_str()],
        vec!["read", "--for", "flywheel"],
    ] {
        let read = over(&copy, Some(&live.flywheel), &scratch, &args)
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        assert!(
            read.text.contains("a note for flywheel"),
            "{args:?}: {}",
            read.text
        );
    }
    assert_eq!(std::fs::read(&copy).unwrap(), before);
}

#[test]
fn journal_show_over_a_copy_shows_an_own_line_and_refuses_anothers() {
    let live = live("show");
    let copy = live.copy("yard-1000.db");
    let scratch = live.scratch();
    let db = rusqlite::Connection::open(&copy).unwrap();
    let id_of = |role: &str| -> String {
        db.query_row("SELECT id FROM journal WHERE role = ?1", [role], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
        .to_string()
    };
    let (mine, theirs) = (id_of("flywheel"), id_of("surveyor"));
    drop(db);
    let shown = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["journal", "show", &mine],
    )
    .unwrap();
    assert!(shown.text.contains("flywheel's own line"), "{}", shown.text);
    let refused = over(
        &copy,
        Some(&live.flywheel),
        &scratch,
        &["journal", "show", &theirs],
    );
    assert!(refused.unwrap_err().to_string().contains("only its own"),);
}

#[test]
fn run_in_routes_backup_reads_with_no_yardd() {
    let live = live("routes");
    let copy = live.copy("yard-1000.db");
    let ticket = live.ticket.to_string();
    let parsed = cli(&[
        "--backup",
        copy.to_str().unwrap(),
        "ticket",
        "show",
        &ticket,
    ]);
    let token = live.flywheel.clone();
    let shown = crate::cli::run_in(&parsed, &|name| {
        (name == "YARD_TOKEN").then(|| token.clone())
    })
    .unwrap();
    assert!(shown.text.starts_with("backup: "), "{}", shown.text);
    assert!(shown.text.contains("read me"), "{}", shown.text);
}

#[test]
fn a_line_the_chief_wrote_outside_an_activation_is_read_from_a_copy() {
    let live = live("chief");
    let store = Store::open(&live.dir.join("live.db"), Arc::new(SystemClock)).unwrap();
    let chief = token(&store, "chief");
    let line = store
        .with_chief(Some("chief"))
        .with_caller("chief")
        .add_journal("chief's running state", None)
        .unwrap();
    let copy = live.copy("yard-1000.db");
    let scratch = live.scratch();
    let id = line.name();
    for args in [&["journal", "list"][..], &["journal", "show", &id]] {
        let out = over(&copy, Some(&chief), &scratch, args).unwrap();
        assert!(
            out.text.contains("chief's running state"),
            "{args:?}: {}",
            out.text
        );
    }
    // `--backup` runs no query: the copy is queried as a store of its own.
    let rows = Store::open(&copy, Arc::new(SystemClock))
        .unwrap()
        .with_caller("chief")
        .query("SELECT activation, session_id, ticket, text FROM journal_own")
        .unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![
            serde_json::Value::Null,
            serde_json::Value::Null,
            serde_json::Value::Null,
            serde_json::json!("chief's running state"),
        ]]
    );
}

#[test]
fn a_cut_off_copy_is_refused_and_leaves_no_scratch() {
    let live = live("cut-off");
    let copy = live.copy("yard-1000.db.zst");
    let whole = std::fs::read(&copy).unwrap();
    std::fs::write(&copy, &whole[..whole.len() / 2]).unwrap();
    let scratch = live.scratch();
    let refused = over(&copy, Some(&live.flywheel), &scratch, &["ticket", "list"]);
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("unpacking it"), "{why}");
    assert!(entries(&scratch).is_empty(), "{:?}", entries(&scratch));
}

/// A copy made before the migration that keeps open stops has no
/// `ticket_stops` table, and is read as it stands: the stop comes from the
/// ticket's events.
#[test]
fn ticket_show_reads_a_parked_ticket_in_a_copy_without_kept_stops() {
    let live = live("old-stops");
    let store = Store::open(&live.dir.join("live.db"), Arc::new(SystemClock)).unwrap();
    let parked = json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []});
    store.append_event(live.ticket, "parked", &parked).unwrap();
    drop(store);
    let copy = live.copy("yard-1000.db");
    let ticket = live.ticket.to_string();
    let show = || {
        over(
            &copy,
            Some(&live.flywheel),
            &live.scratch(),
            &["ticket", "show", &ticket],
        )
        .unwrap()
    };
    let kept = show();
    rusqlite::Connection::open(&copy)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER ticket_stop_opened; DROP TRIGGER ticket_stop_released;
             DROP TABLE ticket_stops;",
        )
        .unwrap();
    let before = std::fs::read(&copy).unwrap();
    assert_eq!(show(), kept);
    assert_eq!(std::fs::read(&copy).unwrap(), before);
}
