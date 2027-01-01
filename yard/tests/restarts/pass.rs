//! The restart suite's pass kit (t-988): a [`Rig`] whose yardd runs whole
//! passes against the fake GitHub server in `github.rs`, on a bare local
//! remote, with throwaway App keys, a repo table for `example/widgets` and a
//! stand-in `claude` that ends each job through `yard job end`. A case holds
//! one job at a gate while it kills, then waits for the ticket to merge or
//! park. Edit it for: what a real-process case with passes sets up or
//! asserts.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rsa::RsaPrivateKey;
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
use yard::ports::job_runner::{JobKind, JobState};
use yard::store::testing::TicketEvents;
use yard::store::{EventRow, Job, NewTicket, TicketKind};
use yard::types::{IssueNumber, TicketId, Tier};

use super::github::GitHub;
use super::harness::REPO;
use super::hermetic;
use super::worker::Rig;

/// How long a case waits for a ticket to merge or park.
pub const SETTLE_WITHIN: Duration = Duration::from_secs(240);

/// The check the repo runs: the build's widget is there.
const CHECK: &str = "test -f widget.txt";

/// The job a case holds at its gate while it kills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Nothing,
    Build,
    Questions,
    Check,
    Fix,
    /// Every job and the check, one at a time: each takes the gate's file as
    /// it goes on, so the next waits for it again.
    Each,
}

impl Held {
    pub fn kind(self) -> JobKind {
        match self {
            Held::Nothing | Held::Build => JobKind::Build,
            // The first job it holds.
            Held::Each => JobKind::Questions,
            Held::Questions => JobKind::Questions,
            Held::Check => JobKind::Check,
            Held::Fix => JobKind::Fix,
        }
    }
}

/// What the stand-in model does besides building and approving.
#[derive(Clone, Copy, Default)]
pub struct Model {
    /// The question pass asks one question, so the ticket parks.
    pub asks: bool,
    /// The first review gives one finding, so a fix and a verify run.
    pub finds: bool,
    /// The first build ends with a question, so the ticket parks.
    pub build_asks: bool,
}

/// A yardd and worker that run passes, the fake GitHub they reach and the
/// gate a held job waits at.
pub struct Pass {
    pub rig: Rig,
    pub code_host: GitHub,
    /// The gate: the held job goes on once this file exists.
    pub go: PathBuf,
}

/// The shell lines of a job held at `go`'s gate: it writes its pid to
/// `go.pid` as it reaches the gate, waits until `go` exists or its directory
/// is gone, and, stopped by a TERM, writes `go.cancelled` and ends.
fn gate_lines(go: &Path) -> String {
    let cancelled = go.with_extension("cancelled");
    let pid = go.with_extension("pid");
    let dir = go.parent().unwrap();
    format!(
        "trap 'touch {cancelled:?}; exit 143' TERM\n  \
         echo $$ > {pid:?}.tmp && mv {pid:?}.tmp {pid:?}\n  \
         while [ -d {dir:?} ] && [ ! -f {go:?} ]; do sleep 0.05; done\n  "
    )
}

/// The form a build or fix ends `done` with.
const BUILT: &str = r#"{"changed":"- widget.txt holds the widget.","check":"- `test -f widget.txt`: passes","left_out":"","weakened":"none"}"#;

/// The stand-in `claude`: it reads its prompt, the first stream-json line
/// on stdin, answers by the
/// heading it holds, ends its job with `yard job end` as a model job does,
/// and prints a harness result line. `gate` goes at the start of the branch
/// of `held`.
fn fake_claude(marks: &Path, held: Held, model: Model, gate: &str) -> String {
    let at = |kind: Held| {
        if kind == held || held == Held::Each {
            gate
        } else {
            ""
        }
    };
    let questions = match model.asks {
        true => {
            r#"{"questions":["Refuse a fourth item or drop the oldest?"],"description":"ok","estimate":100}"#
        }
        false => r#"{"questions":[],"description":"ok","estimate":100}"#,
    };
    let review = match model.finds {
        true => "if [ -f \"$marks/found\" ]; then end approved '{\"findings\":[]}'; else\n    \
             touch \"$marks/found\"\n    \
             end findings '{\"findings\":[{\"text\":\"P2 widget.txt: the widget is plain\",\
             \"cause\":\"implementation\",\"severity\":\"blocks\"}]}'\n  fi"
            .to_string(),
        false => "end approved '{\"findings\":[]}'".to_string(),
    };
    let build_asks = match model.build_asks {
        true => {
            "if [ ! -f \"$marks/build-asked\" ]; then\n    touch \"$marks/build-asked\"\n    \
             end question '{\"question\":\"Refuse a fourth item or drop the oldest?\",\
             \"kind\":\"design\",\"checked\":\"The ticket does not say.\",\
             \"summary\":\"A fourth item\"}'\n  else\n  "
        }
        false => "if true; then\n  ",
    };
    format!(
        r#"#!/bin/sh
# `yardd` reads the version before it starts an activation (t-1821).
if [ "$1" = --version ]; then echo '1.0.0 (Claude Code)'; exit 0; fi
yard={yard:?}
marks={marks:?}
prompt="$marks/prompt.$$"
# The prompt is the first stream-json line; stdin stays open after it.
# Its text starts after `"text":"`, so its heading starts a line too.
head -n 1 | awk '{{ sub(/"text":"/, "\n"); gsub(/\\n/, "\n"); print }}' > "$prompt"
# An end refused because yardd is down is sent again once a second, as a
# model told "yardd is not answering" tries again.
end() {{
  while :; do
    printf '%s' "$2" | "$yard" job end "$1" --form - > "$marks/end.$YARD_JOB" 2>&1; code=$?
    said=$(cat "$marks/end.$YARD_JOB")
    printf '%s\n' "$said" >> "$marks/ends.log"
    case "$said" in *"is not answering"*) sleep 1 ;; *) break ;; esac
  done
  echo "$YARD_JOB $1 $code" >> "$marks/ended"
  # A case holds a job between its recorded end and its exit with `ending`.
  while [ -f "$marks/ending" ]; do sleep 0.05; done
}}
has() {{ grep -q "$1" "$prompt"; }}
if has '^# Verify fixes on'; then
  form=''
  for id in $(grep -o '^- \[[0-9]*\]' "$prompt" | tr -dc '0-9\n'); do
    form="$form${{form:+,}}\"$id\":\"closed\""
  done
  end approved "{{\"findings\":{{$form}}}}"
elif has '^# Fix review findings on'; then
  {fix}echo fixed >> widget.txt
  end done '{built}'
elif has '^# Review'; then
  {reviewing}{review}
elif has '^# Questions on'; then
  {asking}end done '{questions}'
elif has '^# Diagnose'; then
  end done '{{"verdict":"confirmed","symptoms":"the widget is missing"}}'
else
  {build_asks}{build}echo built > widget.txt
  end done '{built}'
  fi
fi
printf '%s\n' "{{\"type\":\"result\",\"is_error\":false,\"model_usage_since_last_result\":{{\"model\":{{\"costUSD\":0.25}}}},\"session_id\":\"s-$$\",\"result\":\"Done.\"}}"
"#,
        yard = env!("CARGO_BIN_EXE_yard"),
        fix = at(Held::Fix),
        asking = at(Held::Questions),
        build = at(Held::Build),
        reviewing = at(Held::Each),
        built = BUILT,
    )
}

/// `git` in `dir`, which must succeed.
fn git(dir: &Path, args: &[&str]) {
    let out = hermetic::command(hermetic::git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The bare `remote.git` in `root` with one commit on main, the worker's
/// clone of it and the worker's own bare repository, whose `origin` it is.
fn seed(root: &Path, worker: &Path) {
    let remote = root.join("remote.git");
    git(
        root,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    let clone = worker.join("clones").join(REPO);
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    fs::write(clone.join("README"), "widgets\n").unwrap();
    git(&clone, &["add", "README"]);
    git(&clone, &["commit", "-q", "-m", "first"]);
    git(&clone, &["push", "-q", "origin", "main"]);
    let bare = worker.join("bare").join(REPO);
    fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(
        &bare,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    // The worker refuses a bare root another user could reach or rename, so
    // every directory from the scratch root down is private, whatever the
    // caller's umask.
    for private in [
        root.to_path_buf(),
        worker.to_path_buf(),
        worker.join("bare"),
        worker.join("bare/example"),
    ] {
        fs::set_permissions(private, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
}

impl Pass {
    /// A rig, not started, whose `held` job waits at the gate and whose
    /// model does as `model` says.
    pub fn new(name: &str, held: Held, model: Model) -> Pass {
        let mut rig = Rig::new(name);
        let root = rig.yard.root.path().to_path_buf();
        seed(&root, rig.dir());
        let github = GitHub::serve(&root.join("remote.git"));
        let marks = root.join("marks");
        fs::create_dir_all(&marks).unwrap();
        let go = marks.join("go");
        let gate = match held {
            Held::Each => format!("{}rm -f {go:?}\n  ", gate_lines(&go)),
            _ => gate_lines(&go),
        };
        let claude = root.join("claude");
        fs::write(&claude, fake_claude(&marks, held, model, &gate)).unwrap();
        fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Throwaway App keys: the server takes any JWT, yardd must sign one.
        let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
        let pem = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        for app in ["agents", "reviewer"] {
            fs::write(root.join(format!("keys/{app}.pem")), pem.as_bytes()).unwrap();
        }
        let check = match held {
            Held::Check | Held::Each => format!("{gate}{CHECK}"),
            _ => CHECK.to_string(),
        };
        let repo = format!(
            "[repos.\"{REPO}\"]\nbase_branch = \"main\"\nrole = \"flywheel\"\ncheck = {check:?}\n\
             ci_start_minutes = 15\nrequired_checks = [\"ci\"]\nmain_checks = [\"ci\"]\n\n"
        );
        let url = github.url.clone();
        rig.yard.edit_config(|text| {
            text.replacen("[repos]\n\n", &repo, 1)
                .replacen(
                    "api = \"https://api.github.com\"",
                    &format!("api = {url:?}"),
                    1,
                )
                .replacen(
                    "program = \"claude\"",
                    &format!("program = {:?}", claude.display().to_string()),
                    1,
                )
        });
        rig.with_url();
        Pass {
            rig,
            code_host: github,
            go,
        }
    }

    /// Start yardd, the runner and the worker, and wait for the worker.
    pub fn start(&mut self) {
        self.rig.yard.start();
        self.rig.start_runner();
        self.rig.start_worker();
        self.rig.wait_registered();
    }

    /// Start yardd again after a kill, and the worker too when it is down;
    /// once the worker has registered with it.
    pub fn restart_yardd(&mut self) {
        self.rig.mark_unregistered();
        self.rig.yard.start();
        if !self.rig.alive().1 {
            self.rig.start_worker();
        }
        self.rig.wait_registered();
    }

    /// A new ticket on the repo, for yardd's dispatcher to pick.
    pub fn ticket(&self) -> TicketId {
        self.ticket_with(None)
    }

    /// [`Pass::ticket`], imported from `github_issue` when there is one.
    pub fn ticket_with(&self, github_issue: Option<IssueNumber>) -> TicketId {
        let store = self.rig.yard.store();
        let ticket = store.new_ticket(&NewTicket {
            github_issue,
            repo: REPO.to_string(),
            title: "Build the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        });
        ticket.unwrap().id
    }

    pub fn events(&self, ticket: TicketId) -> Vec<EventRow> {
        self.rig.yard.store().events(ticket).unwrap()
    }

    pub fn names(&self, ticket: TicketId) -> Vec<String> {
        let events = self.events(ticket).into_iter();
        events.map(|event| event.name).collect()
    }

    /// How many of the ticket's events are named `name`.
    pub fn count(&self, ticket: TicketId, name: &str) -> usize {
        let names = self.names(ticket).into_iter();
        names.filter(|n| n == name).count()
    }

    /// The ticket's jobs of `kind`.
    pub fn jobs(&self, ticket: TicketId, kind: JobKind) -> Vec<Job> {
        let jobs = self.rig.jobs_of(ticket).into_iter();
        jobs.filter(|job| job.kind == kind).collect()
    }

    /// The key of the ticket's one unfinished job of `kind`, once it has
    /// reached the gate.
    pub fn held(&self, ticket: TicketId, kind: JobKind) -> String {
        self.wait("the held job to reach its gate", || {
            self.go.with_extension("pid").exists()
        });
        let mut running: Vec<Job> = self.jobs(ticket, kind);
        running.retain(|job| job.state.is_none());
        assert_eq!(running.len(), 1, "{running:?}\n{}", self.report(ticket));
        running.remove(0).key
    }

    /// The pid the held job wrote as it reached the gate.
    pub fn gate_pid(&self) -> i32 {
        let pid = fs::read_to_string(self.go.with_extension("pid")).unwrap();
        pid.trim().parse().unwrap()
    }

    /// Let the held job go on.
    pub fn open(&self) {
        fs::write(&self.go, "").unwrap();
    }

    /// Wait until `done`, or fail naming `what` with the logs.
    pub fn wait(&self, what: &str, done: impl FnMut() -> bool) {
        let seen = self.rig.yard.wait_for(SETTLE_WITHIN, done, || {});
        assert!(seen, "waited for {what}\n{}", self.logs());
    }

    /// Where the ticket stands: `merged`, or the stop yardd's dispatcher
    /// stands it down for; `None` while it moves.
    pub fn standing(&self, ticket: TicketId) -> Option<String> {
        let events = self.events(ticket);
        if let Some(stop) = yard::dispatcher::stopped(&events) {
            return Some(stop.to_string());
        }
        let merged = events.iter().any(|event| event.name == "merge.done");
        merged.then(|| "merged".to_string())
    }

    /// Wait until the ticket is merged or parked with no job left running;
    /// where it stands. What t-934 says must hold after a restart.
    pub fn settle(&self, ticket: TicketId) -> String {
        let settled = self.rig.yard.wait_for(
            SETTLE_WITHIN,
            || {
                self.standing(ticket).is_some()
                    && self.rig.jobs_of(ticket).iter().all(|j| j.state.is_some())
            },
            || {},
        );
        assert!(settled, "the ticket never settled\n{}", self.report(ticket));
        let standing = self.standing(ticket).unwrap();
        if standing != "merged" {
            assert_eq!(standing, "parked", "{}", self.report(ticket));
            let park = self
                .events(ticket)
                .into_iter()
                .rfind(|e| e.name == "parked");
            let reason = park.as_ref().map(|park| park.payload["reason"].clone());
            assert!(
                reason
                    .as_ref()
                    .and_then(|r| r.as_str())
                    .is_some_and(|r| !r.is_empty()),
                "a park with no reason: {park:?}"
            );
        }
        standing
    }

    /// worker.md section 5: the job `key` outlived the restart and succeeded,
    /// or ended `lost` and a later job of its kind ran in its place and
    /// succeeded; never run twice while it lived.
    pub fn assert_outlived_or_reran(&self, ticket: TicketId, key: &str) -> Job {
        let jobs = self.rig.jobs_of(ticket);
        let at = jobs.iter().position(|job| job.key == key).unwrap();
        let job = jobs[at].clone();
        if job.state == Some(JobState::Succeeded) {
            return job;
        }
        assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
        let lost = ended_lost(&job);
        assert!(
            lost,
            "{key} failed but not as lost: {job:?}\n{}",
            self.report(ticket)
        );
        let rerun = jobs[at + 1..]
            .iter()
            .any(|later| later.kind == job.kind && later.state == Some(JobState::Succeeded));
        assert!(
            rerun,
            "{key} was lost and never ran again\n{}",
            self.report(ticket)
        );
        job
    }

    /// The ticket's events and jobs, and the logs: for a failure message.
    pub fn report(&self, ticket: TicketId) -> String {
        format!(
            "events: {:?}\njobs: {:?}\n{}",
            self.names(ticket),
            self.rig.jobs_of(ticket),
            self.logs()
        )
    }

    /// yardd's, the worker's and the runner's logs, what the server refused
    /// and what `yard job end` said.
    pub fn logs(&self) -> String {
        let marks = self.marks();
        format!(
            "yardd:\n{}\nworker:\n{}\nrunner:\n{}\ngithub refused: {:?}\njob ends:\n{}\njob files:\n{}",
            self.rig.yard.log(),
            self.rig.log("worker"),
            self.rig.log("runner"),
            self.code_host.refused(),
            fs::read_to_string(marks.join("ends.log")).unwrap_or_default(),
            self.job_files()
        )
    }

    /// Each job's state files on the worker, with the short ones' text.
    fn job_files(&self) -> String {
        let mut out = String::new();
        let jobs = fs::read_dir(self.rig.dir().join("state"))
            .into_iter()
            .flatten();
        for job in jobs.flatten() {
            for file in fs::read_dir(job.path()).into_iter().flatten().flatten() {
                let text = fs::read_to_string(file.path()).unwrap_or_default();
                let tail: String = text
                    .chars()
                    .rev()
                    .take(1500)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                out += &format!("{}:\n{tail}\n", file.path().display());
            }
        }
        out
    }
}

/// Whether the job ended `lost`: its copied `exit` says so, or yardd
/// recorded a lost log in place of the job's own, as when its dir is gone.
pub fn ended_lost(job: &Job) -> bool {
    let logged = job
        .log
        .as_deref()
        .is_some_and(|log| log.starts_with("lost"));
    exit_marker(job).trim() == "lost" || logged
}

/// What the job's copied `exit` file says, next to the log yardd recorded.
pub fn exit_marker(job: &Job) -> String {
    let log = PathBuf::from(job.log.as_deref().unwrap_or_default());
    fs::read_to_string(log.with_file_name("exit")).unwrap_or_default()
}

impl Pass {
    /// What t-934 asks of a held job after a restart: it outlived the
    /// restart or ended `lost` and ran again, and exactly one job of its
    /// kind succeeded, so none ran twice.
    pub fn assert_once(&self, ticket: TicketId, key: &str) {
        let job = self.assert_outlived_or_reran(ticket, key);
        let succeeded = self.jobs(ticket, job.kind).into_iter();
        let succeeded: Vec<Job> = succeeded
            .filter(|job| job.state == Some(JobState::Succeeded))
            .collect();
        assert_eq!(succeeded.len(), 1, "{succeeded:?}\n{}", self.report(ticket));
    }

    /// Kill the job `key`'s supervisor, the pid its `lock` names first, and
    /// the held harness, with SIGKILL: the job's processes die with no `exit`.
    pub fn kill_job(&self, key: &str) {
        let lock = fs::read_to_string(self.job_dir(key).join("lock")).unwrap();
        let supervisor: i32 = lock.split_whitespace().next().unwrap().parse().unwrap();
        for pid in [supervisor, self.gate_pid()] {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    /// Hold each job after its end is recorded until `release_ending`, so a
    /// case can kill yardd before the job's exit.
    pub fn hold_ending(&self) {
        fs::write(self.marks().join("ending"), "").unwrap();
    }

    /// Let jobs held by `hold_ending` exit.
    pub fn release_ending(&self) {
        fs::remove_file(self.marks().join("ending")).unwrap();
    }

    /// Wait until the job `key`'s end is recorded.
    pub fn wait_ended(&self, key: &str) {
        let ended = self.marks().join("ended");
        let line = format!("{key} ");
        self.wait("the job's end to be recorded", || {
            let ended = fs::read_to_string(&ended).unwrap_or_default();
            ended
                .lines()
                .any(|l| l.starts_with(&line) && l.ends_with(" 0"))
        });
    }

    fn marks(&self) -> &Path {
        self.go.parent().unwrap()
    }

    /// The job `key`'s directory on the worker.
    pub fn job_dir(&self, key: &str) -> PathBuf {
        self.rig.dir().join("state").join(key)
    }

    /// The ticket's `parked` events.
    pub fn parks(&self, ticket: TicketId) -> Vec<EventRow> {
        let events = self.events(ticket).into_iter();
        events.filter(|event| event.name == "parked").collect()
    }
}
