//! Printed and typed times in the owner's time zone (contracts.md, Printed
//! times). The zone is the process's, so the test runs in a process of its
//! own. The `yard` it runs has `TZ=UTC`, as a role's shell does.

use crate::hermetic;
use crate::own_process;

use std::path::Path;
use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{ConductorError, Report};
use yard::config::Config;
use yard::dispatcher::Dispatcher;
use yard::ports::clock::fake::FakeClock;
use yard::ports::github::BaseCi;
use yard::service::{Lanes, Shared};
use yard::store::cards::set_process_zone;
use yard::store::{
    NewPost, NewTicket, PostKind, Reason, Store, StoreError, TicketKind, Waiting, shown_at,
};
use yard::types::{TicketId, Tier, Timestamp};

/// The one ticket is left where it is.
struct NoPasses;

impl Lanes for NoPasses {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to run")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<yard::store::EventRow>, ConductorError> {
        unreachable!("no ticket to adopt")
    }
}

/// 2026-01-01T00:00Z, where the clock starts.
const START: i64 = 1_767_225_600_000;
/// 2026-12-24T21:13Z, 1:13 pm in Los Angeles.
const AT: i64 = 1_798_146_780_000;
const SHOWN: &str = "2026-12-24 1:13 pm PST";

fn run(config: &Path, args: &[&str]) -> Output {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("TZ", "UTC")
        .arg("--config")
        .arg(config)
        .arg("--direct")
        .args(args)
        .output()
        .unwrap()
}

fn yard(config: &Path, args: &[&str]) -> String {
    let output = run(config, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn times_are_shown_and_typed_in_the_configured_zone() {
    if !own_process::is_child(
        module_path!(),
        "times_are_shown_and_typed_in_the_configured_zone",
        &[],
    ) {
        return;
    }
    let dir = hermetic::temp_path("zone");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A single-host config: the example is the box's, with a worker.
    let example = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
    assert!(example.contains("\n# [console]\n"));
    let zoned = |name: &str, zone: &str| {
        let path = dir.join(name);
        let console = format!("\n[console]\nlisten = \"127.0.0.1:7878\"\ntime_zone = \"{zone}\"\n");
        let text = example.replace("\n# [console]\n", &console);
        // Give the example's surveyor a charter so that it has a brief.
        let text = text
            .replace(
                "# authority = \"authority.md\"",
                "authority = \"authority.md\"",
            )
            .replace(
                "[roles.surveyor]\n",
                "[roles.surveyor]\ncharter = \"charter.md\"\n",
            );
        std::fs::write(&path, text).unwrap();
        path
    };
    std::fs::create_dir_all(dir.join("briefs")).unwrap();
    let preamble = include_str!("../briefs/activation.md");
    std::fs::write(dir.join("briefs/activation.md"), preamble).unwrap();
    std::fs::write(dir.join("authority.md"), "Authority.\n").unwrap();
    std::fs::write(dir.join("charter.md"), "## May decide\n\nNothing.\n").unwrap();
    let path = zoned("yard.toml", "America/Los_Angeles");
    let elsewhere = zoned("elsewhere.toml", "Europe/Berlin");
    set_process_zone(Some("America/Los_Angeles")).unwrap();

    let config = Config::load(&path).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(START)));
    let store = Store::open(&config.database, clock.clone()).unwrap();

    // Typed times: without `Z` in the zone, with it in UTC, stored as UTC.
    let add = |when: &str| store.add_commitment("surveyor", when, when, 30);
    for (typed, stored) in [
        ("at:2026-12-26T16:15", "at:2026-12-27T00:15Z"),
        ("at:2026-07-01T09:00", "at:2026-07-01T16:00Z"),
        // The hour that comes twice: the first.
        ("at:2026-11-01T01:30", "at:2026-11-01T08:30Z"),
        ("at:2026-12-27T00:15Z", "at:2026-12-27T00:15Z"),
    ] {
        assert_eq!(add(typed).unwrap().trigger, stored, "{typed}");
    }
    let skipped = add("at:2027-03-14T02:30").unwrap_err();
    assert!(
        matches!(&skipped, StoreError::SkippedTime(t) if t == "2027-03-14T02:30"),
        "{skipped}"
    );
    assert!(skipped.to_string().contains("skipped"), "{skipped}");
    // The repeated hour is told apart by the zone's name.
    assert_eq!(
        [1_793_521_800_000, 1_793_525_400_000].map(|at| shown_at(Timestamp(at))),
        ["2026-11-01 1:30 am PDT", "2026-11-01 1:30 am PST"]
    );

    // A reminder typed in the zone, fired at its time.
    clock.advance(Duration::from_millis((AT - START - 3_600_000) as u64));
    let reminder = add("at:2026-12-24T13:13").unwrap();
    assert_eq!(reminder.trigger, "at:2026-12-24T21:13Z");
    let mut dispatcher = Dispatcher::new(
        Config::load(&path).unwrap(),
        clock.clone(),
        Arc::new(NoPasses),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    clock.advance(Duration::from_secs(3600));
    dispatcher.tick().unwrap();
    let post = |body: &str| {
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.into(),
            })
            .unwrap()
            .id
    };
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".into(),
            title: "Count walnuts".into(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;

    // Text stored before the change is not rewritten.
    let topic = post("Old reminder\ntime: 2026-12-24T21:13Z").to_string();
    store
        .wait_set(ticket, &Waiting::new(Reason::LaneCap).on("lane-host"))
        .unwrap();

    let read = yard(&path, &["read", "--topic", &topic]);
    assert!(read.contains(&format!("\t{AT}\t")), "{read}");
    assert!(read.contains(r"time: 2026-12-24T21:13Z"), "{read}");
    assert_eq!(read, yard(&elsewhere, &["read", "--topic", &topic]));

    let fired = yard(&path, &["read", "--for", "surveyor", "--kind", "due"]);
    assert!(fired.contains(&format!(r"time: {SHOWN}")), "{fired}");
    assert!(fired.contains(&format!(r"trigger: at:{SHOWN}")), "{fired}");

    let ticket = ticket.to_string();
    let subject = format!("topic:{topic}");
    for args in [
        &["ticket", "show", &ticket][..],
        &["commitment", "list"],
        &[
            "activation",
            "brief",
            "--role",
            "surveyor",
            "--subject",
            &subject,
        ],
    ] {
        let text = yard(&path, args);
        assert!(text.contains(SHOWN), "{args:?}: {text}");
    }
    // `--json` does not depend on the zone.
    for args in [
        &["ticket", "show", &ticket, "--json"][..],
        &["commitment", "list", "--json"],
    ] {
        let json = yard(&path, args);
        assert!(!json.contains(" PST"), "{args:?}: {json}");
        assert_eq!(json, yard(&elsewhere, args), "{args:?}");
    }

    // The command prints the time it understood.
    let added = yard(
        &path,
        &[
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "at:2099-12-26T16:15",
            "--then",
            "look",
            "--no-event",
            "a real deadline",
        ],
    );
    assert!(added.contains("2099-12-26 4:15 pm PST"), "{added}");

    // A trial's typed start follows the reminder's rules. These are past
    // times: a start after now is refused.
    for (typed, instant) in [
        ("2025-12-26T16:15", 1_766_794_500_000_i64),
        ("2025-07-01T09:00", 1_751_385_600_000),
        // The hour that comes twice: the first.
        ("2025-11-02T01:30", 1_762_072_200_000),
        ("2025-12-27T00:15Z", 1_766_794_500_000),
    ] {
        let args = ["stats", "pipeline", "--since", typed, "--json"];
        let json: serde_json::Value = serde_json::from_str(&yard(&path, &args)).unwrap();
        assert_eq!(json["trial"]["from"], instant, "{typed}");
    }
    let refused = run(&path, &["stats", "pipeline", "--since", "2026-03-08T02:30"]);
    let why = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success() && why.contains("skipped"),
        "{why}"
    );

    // A session's start, in its column.
    let job = format!("{}-build-100-1", ticket);
    let line = serde_json::json!({"kind": "said", "at": AT, "text": "hello"});
    store.log_append(&job, 0, &[line]).unwrap();
    let sessions = yard(&path, &["session", "list"]);
    let columns: Vec<&str> = sessions.trim_end().split('\t').collect();
    let other = yard(&elsewhere, &["session", "list"]);
    assert_eq!(columns.len(), other.trim_end().split('\t').count());
    assert!(columns.contains(&SHOWN), "{sessions}");

    let _ = std::fs::remove_dir_all(&dir);
}
