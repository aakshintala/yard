//! The activation engine's tests (ticket R5 and on): the shared `Harness`
//! and its helpers, and one file per area.
//!
//! Holds: the harness every activation test builds on.
//!
//! Edit it for: a helper two areas share; an area's own helpers stay in
//! its file.

mod alert_answers;
mod attach;
mod callers;
mod compaction;
mod concerns;
mod cost;
mod declared;
mod edit;
mod ends;
mod failing;
mod failures;
mod hand_up;
mod handoff;
mod helpers;
mod host_fit;
mod kept;
mod limits;
mod lost_host;
mod met;
mod moves;
mod owner_availability;
mod owner_messages;
mod owner_threads;
mod pass;
mod patient_sweeps;
mod pick_host;
mod post_edits;
mod prompt_cache;
mod reminders;
mod resume;
mod role_alerts;
mod role_guide;
mod role_names;
mod role_skills;
mod role_sweeps;
mod sessions;
mod settlement;
mod shared_charter;
mod standing;
mod standup;
mod standup_console;
mod starts;
mod status;
mod stop_sweeps;
mod sweeps;
mod target_check;
mod thread_skills;
mod ticket_wait;
mod tool_check;
mod triggers;
mod unstarted;
mod wake_models;
mod warm;

use crate::StoreConfig;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobOutput;
use crate::ports::job_runner::Usage;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::store::testing::TicketEvents;
use crate::store::testing::ticket;
use crate::store::{
    ActivationState, EndReason, LessonKind, NewLesson, NewPost, PostFilter, PostKind, SessionDay,
    SubjectKind,
};

pub(super) const ROLE: &str = "flywheel";
pub(super) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) struct Harness {
    pub(super) store: Store,
    pub(super) clock: Arc<FakeClock>,
    pub(super) config: Config,
    pub(super) jobs: FakeJobRunner,
    /// Holds the role's charter; removed when the harness drops.
    pub(super) _dir: crate::testing::TempDir,
}

impl Harness {
    pub(super) fn tick(&self) -> Vec<i64> {
        tick(&self.store, &self.config, &self.jobs).unwrap()
    }

    pub(super) fn rows(&self) -> Vec<Activation> {
        let mut rows = self.store.activations(None, None).unwrap();
        rows.reverse();
        rows
    }

    pub(super) fn row(&self, id: i64) -> Activation {
        self.store.activation(id).unwrap()
    }

    pub(super) fn post(
        &self,
        sender: &str,
        to: &str,
        kind: PostKind,
        reply_to: Option<i64>,
    ) -> i64 {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| to.to_string()),
            kind,
            ticket: None,
            reply_to,
            body: "hello".to_string(),
        };
        // A role's reply starts the role only when it concerns it (t-1465):
        // another role's names it here. The owner's reply tags who it is to
        // (t-3019).
        let tags: Vec<String> = match reply_to {
            Some(_) if sender == "owner" && !["", "owner", "yardd", "all"].contains(&to) => {
                vec![to.to_string()]
            }
            Some(_) if ![ROLE, "owner", "yardd"].contains(&sender) => vec![ROLE.to_string()],
            _ => Vec::new(),
        };
        self.store
            .write_post_fyi(&new, &tags, &[], (None, None), None, None, &[])
            .unwrap()
            .id
    }

    /// `post` on `ticket`: a root, or a reply to `reply_to`.
    pub(super) fn post_on(&self, sender: &str, to: &str, ticket: TicketId) -> i64 {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: "about the ticket".to_string(),
        };
        self.store.new_post(&new).unwrap().id
    }

    pub(super) fn alerts(&self) -> Vec<String> {
        let filter = PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        self.store
            .read_posts(&filter)
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert)
            .map(|post| format!("{}\n\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    pub(super) fn park(&self, ticket: TicketId) -> i64 {
        self.park_saying(ticket, "job_failed")
    }

    pub(super) fn park_saying(&self, ticket: TicketId, reason: &str) -> i64 {
        let payload = json!({"step": "build", "reason": reason});
        self.store
            .append_event(ticket, "parked", &payload)
            .unwrap()
            .seq
    }
}

/// A store and config where `flywheel` activates with `role` added to
/// its table, and a daily budget unless `role` sets one.
pub(super) fn harness(role: &str) -> Harness {
    let budget = match role.contains("max_tokens_per_day") {
        true => "",
        false => "max_tokens_per_day = 100000000\n",
    };
    build(&format!("{budget}{role}"))
}

/// Make `roles` the set-up roles the store's cards may name, without a table
/// each: a table would have `yardd` start activations of them.
pub(super) fn set_up(h: &mut Harness, roles: &[&str]) {
    let mut routing = h.config.park_routing();
    routing.set_up = roles.iter().map(|role| role.to_string()).collect();
    let (spare, _) = crate::store::testing::store();
    h.store = std::mem::replace(&mut h.store, spare).with_routing(routing);
}

/// [`harness`] with the role's table as written: no budget unless it
/// sets one.
pub(super) fn build(role: &str) -> Harness {
    build_chaired(role, ROLE)
}

/// [`build`] with `chair` as `[roles] standup_chair`.
pub(super) fn build_chaired(role: &str, chair: &str) -> Harness {
    let dir = crate::testing::TempDir::new("activation-charter", "build");
    let charter = dir.join("charter.md");
    let text = format!(
        "# Flywheel\n\nLand tickets.\n{}",
        crate::config::testing::MAY_DECIDE
    );
    std::fs::write(&charter, text).unwrap();
    // Another role's table may name the same charter.
    let role = role.replace("{CHARTER}", &format!("{:?}", charter.display().to_string()));
    let role = role.as_str();
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = crate::config::testing::full("yard.db").replacen(
        "briefs = \"briefs\"",
        &format!("briefs = {:?}", briefs.display().to_string()),
        1,
    ) + &crate::config::testing::authority(dir.path())
        // Two roles or more need a chair named (roles.md section 4).
        + &format!("standup_chair = \"{chair}\"\n")
        + &format!(
            "\n[roles.{ROLE}]\ncharter = {:?}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n{role}\n",
            charter.display().to_string()
        );
    let text = crate::config::testing::team_alerts(&text);
    let mut config = crate::config::testing::parse(&text, Path::new("")).unwrap();
    // A park would make a status note due (roles.md section 3, The status
    // note); `status.rs` turns it back on.
    config.status.every_hours = 0;
    config.jobs.state = dir.join("jobs");
    let clock = Arc::new(FakeClock::new(crate::types::Timestamp(1_000)));
    let store = Store::in_memory(clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    Harness {
        store,
        clock,
        config,
        jobs: FakeJobRunner::new(),
        _dir: dir,
    }
}

/// `yardd` stops and starts again a minute later: a new run.
fn restart_yardd(h: &Harness) {
    h.clock.advance(Duration::from_secs(60));
    h.store.start_yardd_run().unwrap();
}

/// Whether a post waits to be sent to running activation `row`
/// (`docs/design/harness.md` section 2): it is read in that run, so it
/// does not mark the row to run again unless it is never delivered.
fn waits_to_be_sent(store: &Store, row: &Activation) -> bool {
    !row.again
        && store
            .sends_for(&row.job_key())
            .unwrap()
            .iter()
            .any(|send| send.state == "pending")
}

// R15: sessions, boundary prompts and headlines (roles.md section 10).

impl Harness {
    /// Write from activation `id`'s token, as yardd serves its calls;
    /// `None` writes as nobody's.
    pub(super) fn writing(&mut self, id: Option<i64>) {
        let (spare, _) = crate::store::testing::store();
        let store = std::mem::replace(&mut self.store, spare).without_activation();
        self.store = match id {
            Some(id) => store.with_activation(id, ROLE),
            None => store,
        };
    }

    /// The role's decision on `ticket`, addressed to surveyor.
    pub(super) fn decide(&self, ticket: TicketId, body: &str) -> i64 {
        let new = NewPost {
            sender: ROLE.to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Decision,
            ticket: Some(ticket),
            reply_to: None,
            body: format!("A ruling\n{body}"),
        };
        self.store.new_post(&new).unwrap().id
    }

    /// A park on `ticket` that ends `settled`: its activation's id.
    pub(super) fn settled_park(&self, ticket: TicketId) -> i64 {
        self.jobs.hold(true);
        self.park(ticket);
        let [id] = self.tick().try_into().unwrap();
        self.store
            .append_event(ticket, "unparked", &json!({}))
            .unwrap();
        self.jobs.hold(false);
        self.tick();
        assert_eq!(self.row(id).end_reason, Some(EndReason::Settled));
        id
    }

    /// End every running activation: each ticket in `tickets` is
    /// unparked first, so its park settles.
    pub(super) fn end_all(&self, tickets: &[TicketId]) {
        for ticket in tickets {
            self.store
                .append_event(*ticket, "unparked", &json!({}))
                .unwrap();
        }
        self.jobs.hold(false);
        self.tick();
    }

    /// A new park on `ticket` started now, held running: the prompt of
    /// its resumed session.
    pub(super) fn resumed_park(&self, ticket: TicketId) -> String {
        let before = self.jobs.resumed().len();
        self.park(ticket);
        self.jobs.hold(true);
        let [_] = self.tick().try_into().unwrap();
        let resumed = self.jobs.resumed();
        assert_eq!(resumed.len(), before + 1, "not resumed");
        resumed.last().unwrap().1.clone()
    }
}

/// The text of the part `name` of a prompt or brief: from its heading
/// to the next.
pub(super) fn section<'a>(text: &'a str, name: &str) -> &'a str {
    let head = format!("## {name}\n\n");
    let Some(at) = text.find(&head) else {
        return "";
    };
    let body = &text[at + head.len()..];
    &body[..body.find("\n## ").map_or(body.len(), |end| end + 1)]
}

// R16: compaction with state put back (roles.md section 10).

impl Harness {
    /// The alerts `yardd` wrote to the role, body and detail.
    pub(super) fn role_alerts(&self) -> Vec<String> {
        let filter = PostFilter {
            addressee: ROLE,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        self.store
            .read_posts(&filter)
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == ROLE)
            .map(|post| format!("{}\n\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    /// `yard activation restore` for `id`, recording `mark`.
    pub(super) fn restore(&self, id: i64, mark: &str) -> String {
        let hook = json!({"before": 160000, "after": 20000, "mark": mark});
        let (text, shown_seq, hash) = restore(&self.store, &self.config, id).unwrap();
        restored(&self.store, id, &hook, shown_seq, Some(&hash)).unwrap();
        text
    }

    /// The brief `id` would get from the store as it is now.
    pub(super) fn fresh(&self, id: i64) -> crate::brief::Brief {
        self.fresh_at(id, self.store.write_seq().unwrap())
    }

    /// [`Harness::fresh`] for a prompt that will record `read_at`: what is
    /// written after it was written while the brief was built.
    pub(super) fn fresh_at(&self, id: i64, read_at: i64) -> crate::brief::Brief {
        let row = self.row(id);
        let charter = self.config.role(ROLE).charter.unwrap();
        let subject = Subject::parse(&row.subject).unwrap();
        brief_of(
            &self.store,
            &self.config,
            ROLE,
            &charter,
            subject,
            None,
            Default::default(),
            read_at,
            row.standup.is_some(),
        )
        .unwrap()
    }
}
