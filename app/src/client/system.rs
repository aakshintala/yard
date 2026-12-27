//! `GET /api/system`: the System page's read (console-api.md, System), the parts Home's status
//! line and Settings read, and the answers roles recorded in the owner's name, with
//! `POST /api/decisions/{id}/confirm` and `/retract` for one that is pending, `/end` for one that
//! holds, and
//! `POST /api/actions/pause` and `/resume`.

use serde::Deserialize;

use super::picture::{WriteError, write};
use super::{Fetch, Method, ReadError, signed};
use crate::platform::Passkey as Signer;

/// `GET <origin>/api/system`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<System, ReadError> {
    super::read_slow(fetch, &format!("{origin}/api/system"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct System {
    pub hosts: Vec<Host>,
    /// Check times and slot use by repo and machine.
    #[serde(default)]
    pub repo_hosts: Vec<RepoHost>,
    pub mains: Vec<Main>,
    #[serde(default)]
    pub trouble: Vec<Trouble>,
    #[serde(default)]
    pub passkeys: Vec<Passkey>,
    #[serde(default)]
    pub backup: Option<Backup>,
    #[serde(default)]
    pub recorded_answers: Vec<Recorded>,
    #[serde(default)]
    pub running: Vec<Running>,
    /// `yardd`'s version.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub launching: Option<Launching>,
    /// Jobs running longer than `console.stuck_minutes`.
    #[serde(default)]
    pub stuck: u32,
    #[serde(default)]
    pub waiting: Vec<Waiting>,
    /// Unplaced tickets ready for any lane, counted once across machines.
    #[serde(default)]
    pub ready_any_lane: usize,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub quota: Vec<Quota>,
    #[serde(default)]
    pub up_since: Option<i64>,
    #[serde(default)]
    pub deployed: Option<Deployed>,
    /// Set while a deploy of yard is at its drain step: nothing new starts, and it waits for
    /// running jobs.
    #[serde(default)]
    pub draining: Option<Draining>,
    #[serde(default)]
    pub db_bytes: Option<u64>,
    #[serde(default)]
    pub silent: Vec<Silent>,
    #[serde(default)]
    pub start_command: Option<String>,
}

/// Whether yard starts new work, and who paused it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Launching {
    pub on: bool,
    #[serde(default)]
    pub paused_by: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
}

/// A ticket that is not running: parked on the owner or a role, held by a blocker, or ready.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Waiting {
    pub ticket: String,
    pub title: String,
    /// `owner`, `role`, `blocker` or `ready`.
    pub kind: String,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
    /// Why a ready ticket has not started; null before its first tick.
    #[serde(default)]
    pub why: Option<Why>,
    /// A parked ticket's reason and cause; null for a blocked or ready one.
    #[serde(default)]
    pub park: Option<Park>,
}

/// What a park says: its reason in words and the park alert's cause.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Park {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub cause: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Why {
    #[serde(default)]
    pub reason: String,
    /// The host its wait names.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// An open condition: a red main, a host away or past a guard, and the like.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Condition {
    pub name: String,
    pub role: String,
    pub since: i64,
    #[serde(default)]
    pub tickets: Vec<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// A subscription's fuel. `rate` (served as `rate_per_day`, percent a day) and `resets_at` come with Fuel's readings;
/// without them the row shows only what is left.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Quota {
    pub name: String,
    /// The service's name for a reader; a console older than the field sends none.
    #[serde(default)]
    pub service: Option<String>,
    /// The limit's name for a reader, sent with `service`.
    #[serde(default)]
    pub limit: Option<String>,
    pub left: u32,
    /// When it resets, in words: "resets Mon 09:00".
    pub reset: String,
    #[serde(default, alias = "rate_per_day")]
    pub rate: Option<f64>,
    #[serde(default)]
    pub resets_at: Option<i64>,
    /// The percent the console projects is left at the reset, which orders Needs attention.
    #[serde(default)]
    pub at_reset: Option<i64>,
    /// The service's projected exhaustion time, when before reset.
    #[serde(default)]
    pub runs_out_at: Option<i64>,
}

impl Quota {
    /// The service and limit it is grouped and named by, where the console sends both.
    pub fn names(&self) -> Option<(&str, &str)> {
        Some((self.service.as_deref()?, self.limit.as_deref()?))
    }

    /// The limit's full name, for wherever it is named outside its service's group.
    pub fn full_name(&self) -> String {
        match self.names() {
            Some((service, limit)) => format!("{service} {limit}"),
            None => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Deployed {
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Draining {
    /// The started jobs the deploy waits for, checks and a review worker's jobs included.
    pub jobs: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Silent {
    pub role: String,
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Passkey {
    /// Its row id, as `POST /api/passkeys/{id}` takes it (D-326-3).
    pub id: i64,
    pub label: String,
    /// `built_in`, `separate`, or `unknown`. Settings does not draw it: every passkey has its row.
    pub kind: String,
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Backup {
    #[serde(default)]
    pub last_at: Option<i64>,
    pub target: String,
    #[serde(default)]
    pub nightly_at: Option<i64>,
    #[serde(default)]
    pub nightly_ok: Option<bool>,
}

/// A ticket in flight.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Running {
    pub ticket: String,
    pub title: String,
    pub step: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
    /// A job of it has run longer than the stuck threshold.
    #[serde(default)]
    pub stuck: bool,
}

/// `POST <origin>/api/actions/pause`, with the owner's reason when there is one. Signed, as each
/// action button is.
pub fn pause(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    reason: Option<&str>,
) -> Result<(), WriteError> {
    let body = match reason {
        Some(why) => serde_json::json!({ "reason": why }),
        None => serde_json::json!({}),
    };
    signed::write(
        fetch,
        passkey,
        origin,
        "/api/actions/pause",
        body.to_string().as_bytes(),
    )
    .map(|_| ())
}

/// What a resume did: yard runs again, or the console asks the owner to confirm first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resumed {
    Done,
    /// 409 `confirm`: the pause holds a reason or a base branch is red. Each line is one.
    Confirm(Vec<String>),
}

/// `POST <origin>/api/actions/resume`, `{"confirm":true}` once the owner has read the warning.
pub fn resume(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    confirm: bool,
) -> Result<Resumed, WriteError> {
    let path = "/api/actions/resume";
    let body: &[u8] = if confirm {
        br#"{"confirm":true}"#
    } else {
        b"{}"
    };
    let (name, value) =
        super::auth::one_use(fetch, passkey, origin, path, &String::from_utf8_lossy(body))?;
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            body,
            &[(name, &value)],
        )
        .map_err(|super::NoAnswer| WriteError::NoAnswer)?;
    if answer.status == 409 {
        let v: serde_json::Value = serde_json::from_str(&answer.body).unwrap_or_default();
        if v["error"] == "confirm" {
            let lines = v["detail"]
                .as_array()
                .map(|d| {
                    d.iter()
                        .filter_map(|l| l.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            return Ok(Resumed::Confirm(lines));
        }
    }
    super::picture::read_reply(answer).map(|_| Resumed::Done)
}

/// `POST <origin>/api/decisions/<decision>/confirm`: the record is what the owner said.
pub fn confirm(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
) -> Result<(), WriteError> {
    decide(fetch, passkey, origin, decision, "confirm", b"{}")
}

/// `POST <origin>/api/decisions/<decision>/retract`: it is not what the owner said.
pub fn retract(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
) -> Result<(), WriteError> {
    decide(fetch, passkey, origin, decision, "retract", b"{}")
}

/// `POST <origin>/api/decisions/<decision>/end`: a record that holds is over. A session write;
/// `why` is sent only when the owner gave one, so the server's default applies otherwise.
pub fn end(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
    why: Option<&str>,
) -> Result<(), WriteError> {
    let body = match why.map(str::trim).filter(|w| !w.is_empty()) {
        Some(why) => serde_json::json!({ "why": why }).to_string(),
        None => "{}".to_owned(),
    };
    decide(fetch, passkey, origin, decision, "end", body.as_bytes())
}

fn decide(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
    what: &str,
    body: &[u8],
) -> Result<(), WriteError> {
    // A decision is named `D-<ticket>-<n>` or `D-P<topic>-<n>`: anything else is not sent.
    if decision.is_empty()
        || !decision
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(WriteError::Refused("no such answer".into()));
    }
    let path = format!("/api/decisions/{decision}/{what}");
    match what {
        // Confirming approves a keep-list item: signed, as an answer to such a question is
        // (console-api.md, Each signed write). Retracting and ending are session writes.
        "confirm" => signed::write(fetch, passkey, origin, &path, body).map(|_| ()),
        _ => write(fetch, Method::Json, &format!("{origin}{path}"), body).map(|_| ()),
    }
}

/// An answer a role recorded in the owner's name (identities.md section 4a).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recorded {
    pub decision: String,
    /// The owner's words, quoted.
    pub text: String,
    pub role: String,
    pub said_at: i64,
    /// When the role recorded it.
    #[serde(default)]
    pub recorded_at: i64,
    #[serde(default)]
    pub retracted: bool,
    #[serde(default)]
    pub asked: Option<String>,
    #[serde(default)]
    pub covers: Option<String>,
    /// `once`, `until` or `standing`.
    #[serde(default)]
    pub life: String,
    #[serde(default)]
    pub until: Option<i64>,
    #[serde(default)]
    pub ends_when: Option<String>,
    #[serde(default)]
    pub keep_list: Option<String>,
    /// The roles it lets act.
    #[serde(default, rename = "for")]
    pub roles: Vec<String>,
    /// `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Host {
    pub lanes: u32,
    pub lanes_busy: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub builds: u32,
    #[serde(default)]
    pub builds_busy: u32,
    /// The job cap in effect; null for no cap.
    #[serde(default)]
    pub jobs: Option<u32>,
    #[serde(default)]
    pub jobs_busy: u32,
    #[serde(default)]
    pub gauges: Option<Gauges>,
    /// The guards it is past: `disk`, `memory`.
    #[serde(default)]
    pub past: Vec<String>,
    #[serde(default = "yes")]
    pub connected: bool,
    /// When it connected, or when it went away.
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub waiting: Slots,
    #[serde(default)]
    pub worker: Option<Worker>,
    #[serde(default)]
    pub worker_token: Option<Token>,
    /// Why it can run none of a repo's tickets, in words.
    #[serde(default)]
    pub serves_none: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Gauges {
    #[serde(default)]
    pub disks: Vec<Disk>,
    #[serde(default)]
    pub memory: Option<Memory>,
    /// The host's memory floor: the percent of its memory that must stay available.
    #[serde(default)]
    pub min_avail_mem_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Disk {
    pub free_gb: u64,
    pub min_free_gb: u64,
    #[serde(default)]
    pub lanes: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Memory {
    pub total_mb: u64,
    pub avail_mb: u64,
}

/// Distinct tickets waiting for a host's lanes, builds or jobs.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Slots {
    #[serde(default)]
    pub lanes: u32,
    #[serde(default)]
    pub builds: u32,
    #[serde(default)]
    pub jobs: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Worker {
    pub version: String,
    /// Null until the worker's first `capacity`.
    #[serde(default)]
    pub threads: Option<u32>,
    /// Why `yardd` refused its register.
    #[serde(default)]
    pub refused: Option<String>,
}

/// One entry of `repo_hosts[]`: what a repo's checks and builds came to on a machine over the
/// last 7 days. A field with no data is null.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RepoHost {
    pub repo: String,
    pub host: String,
    #[serde(default)]
    pub checks_per_ticket: Option<MeanP90>,
    #[serde(default)]
    pub check_minutes: Option<CheckMinutes>,
    #[serde(default)]
    pub slot_busy_pct: Option<f64>,
    #[serde(default)]
    pub slot_wait_minutes: Option<MedianP90>,
    #[serde(default)]
    pub build_peak_mem_gb: Option<MedianMax>,
    /// Empty when the slot directories were not read.
    #[serde(default)]
    pub slot_dir_gb: Vec<SlotDir>,
    #[serde(default)]
    pub job_builds: Option<JobBuilds>,
    #[serde(default)]
    pub cache_suspect: Option<u32>,
    #[serde(default)]
    pub worktree_build_gb: Option<MedianMax>,
    #[serde(default)]
    pub test_peak_mem_gb: Option<MedianMax>,
    #[serde(default)]
    pub test_disk_gb: Option<MedianMax>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MeanP90 {
    pub mean: f64,
    pub p90: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MedianP90 {
    pub median: f64,
    pub p90: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MedianMax {
    pub median: f64,
    pub max: f64,
}

/// Check and base-run minutes; either pair may be null.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CheckMinutes {
    pub median: Option<f64>,
    pub p90: Option<f64>,
    pub base_median: Option<f64>,
    pub base_p90: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SlotDir {
    pub dir: String,
    pub gb: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct JobBuilds {
    pub count: u32,
    pub slot_minutes: f64,
}

/// A worker's token that wants seeing to: `expires_soon` (with `days`), `not_issued`, `expired`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Token {
    pub state: String,
    #[serde(default)]
    pub days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Main {
    pub repo: String,
    /// `green`, `red` or `running`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Trouble {
    /// `unstarted`, `untriaged`, or a kind the app does not know yet.
    pub kind: String,
    /// Null for a trouble no role owns, such as `backup_push`.
    #[serde(default)]
    pub role: Option<String>,
    pub count: u32,
    pub since: i64,
    /// The thread it links to, when it has one.
    #[serde(default)]
    pub topic: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    #[test]
    fn a_quota_reads_the_served_rate_per_day() {
        let q: Quota = serde_json::from_str(
            r#"{"name":"c","left":50,"reset":"x","resets_at":5,"rate_per_day":4.5,"at_reset":1,"runs_out_at":null}"#,
        )
        .unwrap();
        assert_eq!(q.rate, Some(4.5));
    }

    #[test]
    fn a_host_with_no_job_cap_and_a_worker_with_no_threads_are_read() {
        let mut v: serde_json::Value =
            serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        v["hosts"][0]["jobs"] = serde_json::Value::Null;
        v["hosts"][0]["worker"]["threads"] = serde_json::Value::Null;
        v["waiting"][0]["why"] = serde_json::Value::Null;
        let s: System = serde_json::from_value(v).unwrap();
        assert_eq!(s.hosts[0].jobs, None);
        assert_eq!(s.hosts[0].worker.as_ref().unwrap().threads, None);
        assert_eq!(s.hosts[1].jobs, Some(2));
        let parked = s.waiting.iter().find(|w| w.park.is_some()).unwrap();
        assert_eq!(
            parked.park.as_ref().unwrap().cause,
            "Which disk takes the nightly backup"
        );
    }

    #[test]
    fn system_reads_the_fixture() {
        let fake = Fake::console();
        let s = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/system"]);
        assert_eq!(s.hosts.len(), 2);
        assert_eq!(s.mains[0].repo, "fiber");
        assert_eq!(s.trouble[0].kind, "unstarted");
        assert_eq!(
            (s.passkeys[0].id, s.passkeys[0].label.as_str()),
            (2, "laptop")
        );
        assert_eq!(s.version.as_deref(), Some("0.1.0"));
        assert_eq!(s.running[0].ticket, "t-41");
        assert_eq!(s.recorded_answers[0].decision, "D-131-1");
        assert_eq!(s.recorded_answers[0].state, "pending");
        assert_eq!(
            s.recorded_answers[0].keep_list.as_deref(),
            Some("credentials")
        );
    }

    #[test]
    fn confirm_and_retract_post_an_empty_body_to_the_decision() {
        let fake = Fake::console();
        confirm(&fake, &Passkeys::signing(), "https://y", "D-131-1").unwrap();
        retract(&fake, &Passkeys::signing(), "https://y", "D-P412-1").unwrap();
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/decisions/D-131-1/confirm");
        assert_eq!(written[1].1, "https://y/api/decisions/D-P412-1/retract");
        // Confirming approves a keep-list item: it carries a challenge for this very request.
        // Retracting is a session write.
        assert_eq!(
            fake.headers(),
            [(
                "https://y/api/decisions/D-131-1/confirm".to_owned(),
                "X-Yard-Challenge: c-1".to_owned()
            )]
        );
        assert_eq!(fake.challenges().len(), 1);
        assert!(fake.challenges()[0].contains("/api/decisions/D-131-1/confirm"));
        assert!(
            written
                .iter()
                .all(|(m, _, b)| *m == Method::Json && b == b"{}")
        );
    }

    #[test]
    fn the_page_read_comes_from_each_fixture() {
        use crate::fixtures::system::{PAUSED, QUOTA, TROUBLE};
        let fake = Fake::console();
        let s = get(&fake, "https://y").unwrap();
        assert!(s.launching.as_ref().unwrap().on);
        assert_eq!(s.hosts[0].name, "box");
        assert_eq!(s.waiting.len(), 6);
        assert_eq!(s.quota.len(), 6);
        assert_eq!(
            s.start_command.as_deref(),
            Some("systemctl --user start yardd")
        );
        let t: System = serde_json::from_str(TROUBLE).unwrap();
        assert!(!t.hosts[1].connected);
        assert_eq!(t.hosts[0].past, ["disk", "memory"]);
        assert_eq!(t.conditions.len(), 3);
        assert_eq!(t.silent[0].role, "surveyor");
        let p: System = serde_json::from_str(PAUSED).unwrap();
        let l = p.launching.unwrap();
        assert_eq!(
            (l.on, l.reason.as_deref()),
            (false, Some("Upgrading the box tonight"))
        );
        assert_eq!(p.start_command, None);
        let q: System = serde_json::from_str(QUOTA).unwrap();
        assert_eq!(q.quota[1].left, 12);
    }

    #[test]
    fn pause_and_resume_are_signed_and_carry_the_reason_or_the_confirm() {
        let fake = Fake::console();
        pause(&fake, &Passkeys::signing(), "https://y", Some("Upgrading")).unwrap();
        pause(&fake, &Passkeys::signing(), "https://y", None).unwrap();
        assert_eq!(
            resume(&fake, &Passkeys::signing(), "https://y", true),
            Ok(Resumed::Done)
        );
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/actions/pause");
        assert_eq!(written[0].2, br#"{"reason":"Upgrading"}"#);
        assert_eq!(written[1].2, b"{}");
        assert_eq!(written[2].1, "https://y/api/actions/resume");
        assert_eq!(written[2].2, br#"{"confirm":true}"#);
        assert_eq!(fake.challenges().len(), 3);
    }

    #[test]
    fn a_resume_the_console_wants_confirmed_gives_its_reasons() {
        let fake = Fake::console();
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"confirm","detail":["Paused: Upgrading the box tonight"]}"#,
        );
        assert_eq!(
            resume(&fake, &Passkeys::signing(), "https://y", false),
            Ok(Resumed::Confirm(vec![
                "Paused: Upgrading the box tonight".into()
            ]))
        );
    }

    #[test]
    fn a_decision_name_that_is_not_one_is_not_sent() {
        let fake = Fake::console();
        assert!(confirm(&fake, &Passkeys::signing(), "https://y", "../x").is_err());
        assert!(fake.written().is_empty());
    }
}
