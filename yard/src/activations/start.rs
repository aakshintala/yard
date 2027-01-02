//! Starting role activations and preparing their session prompts.
//!
//! Edit this module when a role run is started or its session is selected.

use super::brief::{run_before, session_age, start_brief, start_text};
use super::pick_host::Picker;
use super::tool_check;
use super::*;
use crate::brief::Owners;
use crate::config::{Model, Role};
use crate::ports::job_runner::live::model_id;
use crate::ports::job_runner::{ActivationJob, JobKind, JobSpec};
use crate::service::actor::Kind;
use crate::session_age::Verdict;
use crate::store::{
    DueSkills, EndReason, HeldSkills, Started, Subject, SubjectKind, TicketKind, Wake,
};
use crate::types::{TicketId, Tier};
use std::path::{Path, PathBuf};

/// Record whether run `id` is on a cheaper model, as it starts, and take
/// the brief's note of one out when it moved to the normal model.
fn keep_model_note(
    store: &Store,
    config: &Config,
    id: i64,
    wake_key: &str,
    brief: &mut String,
) -> Result<(), String> {
    let cheaper = wake_key != wake_model::NORMAL;
    if !cheaper || wake_key == wake_model::PICKED_OPUS {
        let note = crate::briefs::shared(&config.jobs.briefs, crate::briefs::CHEAPER_RUN_FILE)?;
        *brief = brief.replace(&note, "");
    }
    store
        .set_on_wake_model(id, cheaper)
        .map_err(|error| error.to_string())
}

/// Record run `id` as running on `brief`, woken for `reason`, on a cheaper
/// model when `cheaper`.
/// That is written first, so that no message sent to the running run finds it
/// on the normal model when it is not.
fn mark_started(
    store: &Store,
    id: i64,
    cheaper: bool,
    brief: &crate::brief::Brief,
    mut started: Started,
    reason: &str,
) -> Result<(), String> {
    started.stable_hash = brief.stable_hash();
    started.lessons_applied = brief
        .lessons_always
        .iter()
        .chain(&brief.lessons_applied)
        .copied()
        .collect();
    started.lessons_left_out = brief.lessons_left_out.clone();
    store
        .set_on_wake_model(id, cheaper)
        .and_then(|()| store.mark_running_with_reason(id, &started, Some(reason)))
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// `text`, saying that the run is on a cheaper model when it is, and in an
/// owner's thread how it hands up a correction.
pub(super) fn note_cheaper(
    config: &Config,
    text: String,
    wake_key: &str,
) -> Result<String, String> {
    if wake_key == wake_model::NORMAL || wake_key == wake_model::PICKED_OPUS {
        return Ok(text);
    }
    let read = |name| crate::briefs::shared(&config.jobs.briefs, name);
    if wake_key == wake_model::PICKED {
        let note = read(crate::briefs::PICKED_RUN_FILE)?;
        return Ok(format!("{}\n\n{note}", text.trim_end()));
    }
    let mut note = read(crate::briefs::CHEAPER_RUN_FILE)?;
    if wake_key.starts_with(wake_model::OWNER_THREAD) {
        note = format!("{note}\n\n{}", read(crate::briefs::OWNER_THREAD_RUN_FILE)?);
    }
    Ok(format!("{}\n\n{note}", text.trim_end()))
}

/// What a run on the normal model, in the owner's thread of `root`, is told
/// of what cheaper runs posted there: empty with nothing to tell.
fn moved_thread(
    store: &Store,
    config: &Config,
    role: &str,
    root: i64,
    taking_over: bool,
) -> Result<String, String> {
    let answers = store
        .earlier_thread_answers(role, root, taking_over)
        .map_err(|error| error.to_string())?;
    if answers.is_empty() {
        return Ok(String::new());
    }
    let posts: Vec<String> = answers
        .iter()
        .map(|(id, body)| format!("P-{id}:\n{body}"))
        .collect();
    let part = crate::briefs::shared(&config.jobs.briefs, crate::briefs::THREAD_MOVED_FILE)?;
    Ok(part.replace("{{posts}}", &posts.join("\n\n")))
}

/// Records what run `row` of the owner's thread of `root` keeps of it: the
/// move up it was `required` to make, the picks it started on and the thread.
fn record_thread(
    store: &Store,
    role: &Role,
    row: &Activation,
    (root, required): (i64, bool),
    sessions: [Option<i64>; 2],
    normal: &Model,
) -> Result<(), String> {
    let normal_name = normal.recorded();
    if required {
        store
            .record_required_move(&row.role, root, row.id, &normal_name)
            .map_err(|error| error.to_string())?;
    }
    if role.owner_threads.is_some() {
        let picks = wake_model::run_picks(store, role, row, root, sessions, normal)
            .map_err(|error| error.to_string())?;
        store
            .set_run_picks(row.id, &picks)
            .map_err(|error| error.to_string())?;
    }
    store
        .set_owner_thread(row.id, root, &normal_name)
        .map_err(|error| error.to_string())
}

/// Ends the resume prompt of a run that follows run `from` for a changed
/// pick with what it is told of it, and counts the posts that gives.
fn say_repicked(
    store: &Store,
    config: &Config,
    role: &str,
    from: i64,
    (prompt, owners): (&mut String, &mut Owners),
) -> Result<(), String> {
    let (said, posts) = brief::repicked(store, config, from)?;
    *prompt = format!("{}\n\n{said}", prompt.trim_end());
    owners
        .also(store, role, &posts)
        .map_err(|error| error.to_string())
}

/// The job of an activation: what it is told and nothing of a ticket's.
pub(super) fn activation_spec(
    worktree: PathBuf,
    brief: String,
    activation: ActivationJob,
) -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        // No ticket: the key and order name ticket 0 (`Activation::job_key`).
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Activation,
        worktree,
        brief,
        // An activation's brief is not a ticket's text: nothing to pin.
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
        lane: Default::default(),
        token_limit: None,
        // The activation's own token travels in `ActivationJob`; it is not a
        // lane's.
        token: None,
        activation: Some(activation),
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

/// The prompt cache lifetime a run on the model `name` records.
fn prompt_cache_of(config: &Config, role: &Role, name: &str, reason: &str) -> Option<String> {
    (config.harness_for(name).map(|(harness, _)| harness) == Some("claude")).then(|| {
        role.wake_cache
            .entries()
            .into_iter()
            .find(|(key, _)| key == reason)
            .map(|(_, value)| value)
            .unwrap_or_else(|| role.prompt_cache_setting())
            .to_string()
    })
}

/// Put run `id`, not launched yet, on `normal`, in its row and in `spec`,
/// when its prompt gives an owner's post for the first time: that of the
/// session it would resume, `resumed`, else the brief, `fresh`.
#[allow(clippy::too_many_arguments)]
fn move_up_on_owner_words(
    store: &Store,
    config: &Config,
    role: &Role,
    id: i64,
    name: &str,
    normal: &Model,
    reason: &str,
    resumed: Option<(&str, &Owners)>,
    fresh: (&[i64], &Owners),
    spec: &mut JobSpec,
) -> Result<bool, String> {
    let (shown, text, owners) = match resumed {
        Some((prompt, owners)) => (crate::brief::shown_posts(prompt), prompt, owners),
        None => (fresh.0.to_vec(), spec.brief.as_str(), fresh.1),
    };
    if !wake_model::gives_new_owner_words(store, name, shown, text, owners)? {
        return Ok(false);
    }
    let model = normal.recorded();
    let prompt_cache = prompt_cache_of(config, role, &model, reason);
    store
        .set_activation_model(id, &model, &normal.family, prompt_cache.as_deref())
        .map_err(|error| error.to_string())?;
    if let Some(activation) = &mut spec.activation {
        activation.model = model;
        activation.prompt_cache = prompt_cache;
    }
    Ok(true)
}

/// Leave to the next sweep the reminders of `subject`'s batch that its brief
/// has no room for.
fn leave_over_reminders(store: &Store, role: &Role, subject: Subject) -> Result<(), String> {
    if let (Some(Wake::Reminders), Some(batch)) = (subject.wake, subject.id) {
        let over =
            crate::brief::reminders_over(store, role, batch).map_err(|error| error.to_string())?;
        store
            .leave_to_next_sweep(batch, &over)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Settle what a part of the shared sweep runs with, just before it starts:
/// those its brief has no room for go to a further part of the same boundary,
/// and the members that need the role's own model leave a cheaper run, or go
/// on waiting while they are patient. Room
/// comes first: what leaves for it can be all that kept the models apart.
fn split_part(
    store: &Store,
    role: &Role,
    role_name: &str,
    subject: Subject,
    normal: &Model,
) -> Result<(), String> {
    let (Some(Wake::Sweep), Some(batch)) = (subject.wake, subject.id) else {
        return Ok(());
    };
    let failed = |error: crate::store::StoreError| error.to_string();
    let over = crate::brief::sweep_over(store, role, batch).map_err(|error| error.to_string())?;
    store.split_part(batch, &over, false).map_err(failed)?;
    match wake_model::part_choice(store, role, role_name, batch, normal)? {
        Some((_, marked)) => {
            if !store.hold_marked(batch, &marked).map_err(failed)? {
                store.split_part(batch, &marked, true).map_err(failed)?;
            }
        }
        None if !store.part_is_normal(batch).map_err(failed)? => {
            let items = store.current_sweep_items(batch).map_err(failed)?;
            store.hold_marked(batch, &items).map_err(failed)?;
        }
        None => {}
    }
    store.record_part_members(batch).map_err(failed)
}

/// What a launched run's prompt leaves in its session.
struct SessionPrompt<'a> {
    activation: i64,
    wake_key: &'a str,
    revisions: &'a [(i64, i64)],
    fresh: bool,
    owners: &'a Owners,
    /// The run a one-line resume went on from.
    one_line: Option<&'a Activation>,
    /// The write and action cursors of a prompt that is not one line.
    cursor: (i64, i64),
    fixed_hash: String,
    shown_event: Option<i64>,
    handle: &'a str,
}

/// Every prompt stores the point it read the store at, the fixed part the
/// session now holds, the wake key of its model and the conversation it
/// went to.
fn record_session_prompt(
    store: &Store,
    session: &crate::store::RoleSession,
    prompt: SessionPrompt<'_>,
) -> Result<(), String> {
    store
        .set_session_wake_key(session.id, prompt.wake_key)
        .map_err(|error| error.to_string())?;
    store
        .record_post_deliveries(session.id, prompt.revisions, prompt.fresh)
        .map_err(|error| error.to_string())?;
    // Whether the session took the owner's messages is known when the run
    // ends (`Store::end_activation`).
    let given: Vec<i64> = prompt.owners.below.iter().map(|m| m.post).collect();
    store
        .record_owner_messages(session.id, prompt.activation, &given)
        .map_err(|error| error.to_string())?;
    // A one-line resume showed neither the new writes nor the brief's fixed
    // part: the cursor and hash stay where the session last held them, so
    // the next boundary carries what came since.
    let (seq, action, hash) = match prompt.one_line {
        Some(before) => (
            match session.shown_seq {
                Some(seq) => seq,
                None => store
                    .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                    .map_err(|error| error.to_string())?,
            },
            store
                .shown_action(session, before)
                .map_err(|error| error.to_string())?,
            session
                .fixed_hash
                .clone()
                .or(before.stable_hash.clone())
                .unwrap_or_default(),
        ),
        None => (prompt.cursor.0, prompt.cursor.1, prompt.fixed_hash),
    };
    store
        .record_prompt(
            session.id,
            seq,
            prompt.shown_event,
            action,
            &hash,
            prompt.handle,
        )
        .map_err(|error| error.to_string())
}

/// The earlier run `row` restarts that is found by `retry_of`, not by a
/// shared session. The restart of an `unsettled` activation follows that one,
/// and resumes its conversation once with a one-line prompt (section 3); an
/// `improve` run has no session. Apart from `start` to keep its stack frame
/// under the lint's limit.
fn restarted_run(store: &Store, row: &Activation) -> Result<Option<Activation>, String> {
    let earlier = row
        .retry_of
        .map(|id| store.activation(id))
        .transpose()
        .map_err(|error| error.to_string())?;
    Ok(earlier.filter(|earlier| match earlier.end_reason {
        Some(EndReason::Unsettled) => true,
        // A timeout or first failed end whose session this restart does
        // not share (an `improve` run, a ticketless due or wake firing:
        // each is its own session) is found by `retry_of` too, and
        // resumed the same way; the rest go by their shared session.
        Some(EndReason::Timeout) => earlier.session_id != row.session_id,
        Some(EndReason::Failed) => {
            earlier.retry_of.is_none() && !earlier.resumed && earlier.session_id != row.session_id
        }
        _ => false,
    }))
}

/// Add decision posts rendered without revision markers to the delivery ledger.
fn record_decision_revisions(
    store: &Store,
    text: &str,
    revisions: &mut Vec<(i64, i64)>,
) -> Result<(), String> {
    for id in crate::brief::shown_decision_posts(store, text).map_err(|error| error.to_string())? {
        let post = store.post(id).map_err(|error| error.to_string())?;
        revisions.push((id, post.revision));
    }
    Ok(())
}

/// Writes the hooks a tool takes into `worktree` and returns the reviewer's
/// settings, `None` for a tool that takes no rules.
fn tool_settings(
    config: &Config,
    worktree: &Path,
    compaction_hooks: bool,
    tool: Option<harness::RoleCapabilities>,
) -> Result<Option<String>, String> {
    let hooks = compaction_hooks && tool.is_none_or(|tool| tool.hooks);
    hook_settings(worktree, hooks)?;
    // Every reviewer that takes rules is given the owner's auto-mode rules
    // and the authority file, read now, so an owner's edit is in the next
    // launch (roles.md section 1). Such an activation never starts without
    // them.
    tool.is_none_or(|tool| tool.rules)
        .then(|| crate::config::auto_mode::settings(&config.authority))
        .transpose()
}

/// Why `row` may not start now, as `name`. On another machine, its route must
/// be whole. The tool of the model it takes must have passed its check, and
/// the relay its session reaches `yardd` by must be open.
fn held(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
    name: &str,
    versions: &mut tool_check::Versions,
) -> Result<Option<super::hold_alert::Hold>, String> {
    let key = row.job_key();
    let refused = remote::refused(store, config, row).map_err(|error| error.to_string())?;
    if refused.is_some() {
        return Ok(refused);
    }
    let unchecked = tool_check::holds(store, config, jobs, (&row.role, &key), name, versions)
        .map_err(|error| error.to_string())?;
    if unchecked.is_some() {
        return Ok(unchecked);
    }
    Ok(jobs.open_relay(&key).err().map(|error| {
        super::hold_alert::Hold::new(
            super::hold_alert::Hold::port_error(&error, "relay"),
            format!("its relay cannot be opened: {error}"),
        )
    }))
}

/// Whether the ledger marks words of the owner's on `subject` unread.
fn owner_words_wait(store: &Store, role: &str, subject: Subject) -> Result<bool, String> {
    let owners = Owners::fresh(store, role, subject).map_err(|error| error.to_string())?;
    Ok(!owners.below.is_empty())
}

/// Whether the session `id` has no conversation to go on from.
fn session_reset(store: &Store, id: i64) -> Result<bool, String> {
    let session = store.role_session(id).map_err(|error| error.to_string())?;
    Ok(session.job.is_none())
}

/// Places `row` when it has no machine yet, and records why it may not start
/// now, if it may not. Returns whether it waits.
fn waits(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
    name: &str,
    versions: &mut tool_check::Versions,
    picker: &mut Picker,
) -> Result<bool, String> {
    let placed = store.placed(row.id).map_err(|error| error.to_string())?;
    let no_machine = match placed {
        Some(_) => None,
        None => picker
            .place(store, config, jobs, row, name, versions)
            .map_err(|error| error.to_string())?,
    };
    let hold = match no_machine {
        Some(why) => Some(super::hold_alert::Hold::new("machine", why)),
        None => held(store, config, jobs, row, name, versions)?,
    };
    store
        .hold_activation_diagnostic(
            row.id,
            hold.as_ref().map(|hold| {
                (
                    hold.cause.as_str(),
                    hold.detail.as_str(),
                    hold.check_version.as_deref(),
                )
            }),
        )
        .map_err(|error| error.to_string())?;
    Ok(hold.is_some())
}

/// Whether `row` runs on the machine `before` ran on: a conversation is kept
/// on its own, and new work of a role with a list may be placed elsewhere.
fn same_machine(store: &Store, before: &Activation, row: &Activation) -> bool {
    match (store.placed(before.id), store.placed(row.id)) {
        (Ok(Some(before)), Ok(Some(row))) => before.host == row.host,
        _ => false,
    }
}

/// Pin the full pack for command reads and the selected skills for the brief.
fn pin_skills(
    store: &Store,
    config: &Config,
    role: &Role,
    row: &Activation,
    prior: Option<i64>,
) -> Result<(), String> {
    let existing = store
        .activation_skills(row.id)
        .map_err(|error| error.to_string())?;
    let inherited = match prior {
        Some(id) => store
            .activation_skills(id)
            .map_err(|error| error.to_string())?,
        None => None,
    };
    let pin = if let Some(pin) = existing.or(inherited) {
        pin
    } else if let Some(pack) = crate::skills::Pack::of(config) {
        let index = pack.state().index;
        let named = role.skills.clone().unwrap_or_default();
        let (pin, missing) =
            crate::skills::Pin::for_role(&pack.repo, &row.role, &named, index.as_ref());
        for skill in missing {
            let key = format!("roles.{}.skills.{skill}", row.role);
            let quoted = format!("`{key}`");
            let body = format!(
                "A role started without a configured skill\n\n{quoted} names a skill the pack does not hold. `yard skill list` shows what the pack holds."
            );
            store
                .alert_once(&row.role, None, &quoted, &body)
                .map_err(|error| error.to_string())?;
        }
        pin
    } else {
        crate::skills::Pin::for_role("", &row.role, &Default::default(), None).0
    };
    store
        .set_activation_skills(row.id, &pin)
        .map_err(|error| error.to_string())
}

/// Build `row`'s brief, record it with the row running, and start its job.
pub(super) fn start(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
    versions: &mut tool_check::Versions,
    picker: &mut Picker,
) -> Result<bool, String> {
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let normal = role
        .model
        .as_ref()
        .and_then(|step| step.get(Tier::Normal).first())
        .ok_or_else(|| format!("[roles.{}] names no model", row.role))?;
    let subject = Subject::parse(&row.subject).map_err(|error| error.to_string())?;
    // The sequence number the prompt reads the store at, taken before it
    // reads anything: a write made while it is built, or while the
    // activation runs, is after it, so the session's next prompt has it
    // and none is skipped (section 10, `shown_seq`).
    let shown_seq = store.write_seq().map_err(|error| error.to_string())?;
    let shown_action = store.action_seq().map_err(|error| error.to_string())?;
    let key = row.job_key();
    // A Claude Code activation records its role's prompt cache lifetime, `1h`
    // when the role sets none; another harness records none (roles.md section 1).
    // The session this one belongs to and the activation of it this one
    // follows, and whether its harness conversation is resumed: only when
    // the session has one (none after `yard session reset`), after
    // `waiting`, `settled` or `interrupted`, or as the one restart of a
    // `timeout` or `failed` end, on the same model, with a job the runner
    // can resume (section 10, "Sessions"; D-172-1, 2). Any other follows it
    // with a fresh start from a full brief, which carries the earlier final
    // text.
    let session = row
        .session_id
        .map(|id| store.role_session(id))
        .transpose()
        .map_err(|error| error.to_string())?;
    let unsettled = restarted_run(store, row)?;
    // A run that takes over from a cheaper one goes on from none of its
    // session's: it starts fresh from the full brief (D-1777-2).
    let (before, handed_from) = run_before(store, row, unsettled.as_ref())?;
    // A batch's run is counted as having delivered each of its reminders, so
    // those its brief has no room for leave the batch before it is built.
    leave_over_reminders(store, &role, subject)?;
    split_part(store, &role, &row.role, subject, normal)?;
    // The model, by what woke the run and what its session holds. A restart
    // whose session is new goes by the one it follows.
    let sessions = [
        row.session_id,
        unsettled.as_ref().and_then(|earlier| earlier.session_id),
    ];
    let choice = wake_model::choose(store, &role, row, subject, sessions, normal)?;
    let (model, mut wake_key) = (choice.model, choice.key);
    let name = model.recorded();
    if waits(store, config, jobs, row, &name, versions, picker)? {
        return Ok(false);
    }
    // Its route is bound only now, so a held run binds none.
    let route = remote::bind(store, config, row)?;
    // Before the brief reads the decisions: one recorded while it is built is
    // stamped after `seen_at`, so the activation is refused until it reads it.
    store.mark_seen(row.id).map_err(|error| error.to_string())?;
    let reason = wake_model::run_reason(store, row, subject)?;
    let owner_cache = choice.thread.and_then(|_| {
        role.owner_threads
            .as_ref()
            .and_then(|owner| owner.prompt_cache.as_ref())
    });
    let prompt_cache = if let Some(cache) = owner_cache {
        (config.harness_for(&name).map(|(harness, _)| harness) == Some("claude"))
            .then(|| cache.clone())
    } else {
        prompt_cache_of(config, &role, &name, &reason)
    };
    // Without the hooks that put state back, a session is never compacted
    // on purpose: one whose last turn read more than half the window starts
    // fresh, and so does one whose last turn's size is not known, since a
    // job's record does not always give it (section 10).
    let past_half = match (&before, role.compaction_hooks) {
        (Some(before), false) => store
            .activation_last_context(before.id)
            .map_err(|error| error.to_string())?
            .is_none_or(|context| context > role.compact_window_tokens / 2),
        _ => false,
    };
    // A session reset since (`job` cleared) is never resumed. The restart
    // of an `unsettled` end goes by that end's session, which an `improve`
    // run's restart does not share.
    let earlier_reset = match unsettled.as_ref().and_then(|earlier| earlier.session_id) {
        Some(id) => session_reset(store, id)?,
        None => false,
    };
    // The session-age rule (`crate::session_age`): another model or
    // harness starts fresh; past the harness's cache TTL, a transcript over
    // `[jobs] resume_max_tokens` starts fresh with a handoff. The one-line
    // resume of an `unsettled` end is aged by that end's own session, and
    // by its end time when it had none (an `improve` run).
    let aged = match &unsettled {
        Some(earlier) => earlier
            .session_id
            .map(|id| store.role_session(id))
            .transpose()
            .map_err(|error| error.to_string())?,
        None => session.clone(),
    };
    let age = match (&before, &aged, &unsettled) {
        (Some(before), aged, Some(_)) => Some(session_age(
            store,
            config,
            aged.as_ref(),
            before.ended_at,
            before.model.as_deref(),
            before
                .prompt_cache
                .as_deref()
                .filter(|_| owner_cache.is_none()),
            &name,
            choice.thread.is_some() && role.owner_threads.is_some(),
        )?),
        (Some(before), Some(aged), None) => Some(session_age(
            store,
            config,
            Some(aged),
            None,
            before.model.as_deref(),
            before
                .prompt_cache
                .as_deref()
                .filter(|_| owner_cache.is_none()),
            &name,
            choice.thread.is_some() && role.owner_threads.is_some(),
        )?),
        _ => None,
    };
    // The run this one follows because a message changed the pick.
    let repick_from = match handed_from {
        Some(from)
            if wake_model::forced_from(store, row.id)
                .map_err(|error| error.to_string())?
                .is_none() =>
        {
            Some(from)
        }
        _ => None,
    };
    // A covered thread keeps its conversation through a change of effort.
    let covered = choice.thread.is_some() && role.owner_threads.is_some();
    let same_model = |was: Option<&str>| match covered {
        true => was.map(model_id) == Some(model_id(&name)),
        false => was == Some(name.as_str()),
    };
    // The session-age rule decides: inside the TTL, or under the limit, a
    // session is resumed, whatever the window (D-tokens-1).
    let past_half = past_half && age != Some(Verdict::Resume);
    // The one restart of a `timeout` or `failed` end resumes its session,
    // with one line, under the same rules (section 3, How an activation
    // ends; D-tokens-1). Only a first failed end resumes: a later one, or a resume that failed, restarts
    // fresh: the resume may be what failed, and that fresh start keeps its
    // own restart (section 3, Resume). `compacted` lost its state and
    // always starts fresh.
    let stopped = before
        .as_ref()
        .filter(|before| row.retry_of == Some(before.id))
        .and_then(|before| match before.end_reason {
            Some(EndReason::Timeout) => Some(format!(
                "timeout after {} minutes",
                role.activation_max_minutes
            )),
            Some(EndReason::Failed) if before.retry_of.is_none() && !before.resumed => {
                Some("the job failed".to_string())
            }
            _ => None,
        });
    // A restart sent one line gets the owner's messages the ledger marks
    // unread beside it. When the run it would go on from is not known to
    // have used a token, its session may hold nothing at all: the restart
    // is a fresh one, which gives them (section 10, The owner's words).
    let words_unread = match &unsettled {
        Some(earlier) if earlier.tokens.unwrap_or(0) == 0 => {
            owner_words_wait(store, &row.role, subject)?
        }
        _ => false,
    };
    let tool = config
        .harness_for(&name)
        .and_then(|(name, _)| harness::Driver::named(name))
        .map(harness::Driver::role_capabilities);
    let unseen = tool.is_some_and(|tool| tool.compaction == harness::Compaction::Unseen);
    // Held messages are resumed within the same job by the supervisor.
    let resume = before
        .as_ref()
        .filter(|_| !past_half && (!unseen || row.retry_of.is_some()))
        .and_then(|before| {
            let session = match (&unsettled, &session) {
                (Some(_), _) if earlier_reset || words_unread => return None,
                (Some(_), _) => None,
                (None, Some(session)) if session.job.is_some() => Some(session),
                (None, _) => return None,
            };
            let ended_well = unsettled.is_some()
                || stopped.is_some()
                || (repick_from == Some(before.id)
                    && before.end_reason == Some(EndReason::Unsettled))
                || matches!(
                    before.end_reason,
                    Some(EndReason::Waiting | EndReason::Settled | EndReason::Interrupted)
                );
            let handle = before.handle.clone().map(JobHandle)?;
            (ended_well
                && same_machine(store, before, row)
                && age == Some(Verdict::Resume)
                && same_model(before.model.as_deref())
                && jobs.same_harness(&handle, &name)
                && jobs.can_resume(&handle))
            .then_some((before, session, handle))
        });
    // A stand-up turn whose topic session has no conversation yet, and none
    // reset (`yard session reset` and an unrestored compaction both stamp
    // `reset_at`: each asks for a fresh start), goes on from the role's
    // `improve` run of that stand-up when the run ended `settled` within the
    // harness's cache TTL, on the same model and harness: the topic session
    // adopts that conversation as its job (section 4).
    let adopt = match (&resume, row.standup, &session) {
        (None, Some(standup), Some(session))
            if !unseen
                && subject.kind == SubjectKind::Topic
                && session.job.is_none()
                && session.reset_at.is_none() =>
        {
            improve_to_adopt(store, config, jobs, &role, standup, &row.role, normal)?
                .filter(|(run, _)| same_machine(store, run, row))
        }
        _ => None,
    };
    // A session the rule starts fresh for its size is sent its own final
    // text whole and the PR's unsettled findings, not the cut final text
    // alone of the returning-subject block: the brief leaves that copy out
    // (`carried`), so the text is not sent twice.
    let handed = match (&before, age) {
        (Some(before), Some(Verdict::Handoff)) => Some(before),
        _ => None,
    };
    // A resumed conversation keeps the pack it started with, including skills
    // it may look up later that were not selected for its brief.
    let prior = resume
        .as_ref()
        .map(|(run, _, _)| run.id)
        .or_else(|| adopt.as_ref().map(|(run, _)| run.id));
    pin_skills(store, config, &role, row, prior)?;

    let (brief, handoff) = start_brief(
        store,
        config,
        row,
        charter_path,
        subject,
        (handed, handed_from),
        shown_seq,
    )?;
    if store
        .skip_empty_batch_activation(row.id)
        .map_err(|error| error.to_string())?
    {
        return Ok(false);
    }
    let mut handoff = handoff;
    if let Some(root) = choice.thread {
        if wake_key == wake_model::NORMAL {
            let taking_over = handed_from.is_some() && repick_from.is_none();
            let part = moved_thread(store, config, &row.role, root, taking_over)?;
            handoff = format!("{handoff}\n\n{part}").trim().to_string();
        }
        record_thread(store, &role, row, (root, choice.required), sessions, normal)?;
    }
    let text = start_text(config, &brief, &handoff, &wake_key)?;
    let owner_messages = brief.owners.texts();
    let token = crate::service::actor::generate(Kind::Role)
        .map_err(|_| "no random bytes for a token".to_string())?;
    // A role with an account of its own runs there: its token is good only
    // from that account, and a runner that cannot be reached fails the start
    // before anything is recorded of it (roles.md section 7). One on another
    // machine is good only through its relay (role-machines.md section 3).
    let account = match &role.account {
        Some(account) if route.relay.is_none() => Some(
            crate::accounts::user(account)
                .ok_or_else(|| {
                    format!(
                        "[roles.{}] account {account}: this host has no such user",
                        row.role
                    )
                })?
                .0,
        ),
        _ => None,
    };
    jobs.ready(&key).map_err(|error| error.to_string())?;
    mark_started(
        store,
        row.id,
        wake_key != wake_model::NORMAL,
        &brief,
        Started {
            key: key.clone(),
            model: Some(name.clone()),
            family: Some(model.family.clone()),
            brief_bytes: text.len() + owner_messages.iter().map(String::len).sum::<usize>(),
            stable_bytes: brief.stable_bytes,
            resumes: before
                .as_ref()
                .map(|before| before.id)
                .or(adopt.as_ref().map(|(run, _)| run.id)),
            prompt_cache: prompt_cache.clone(),
            ..Started::default()
        },
        &reason,
    )?;
    // Valid while the activation runs; the supervisor's limit bounds it.
    let expires = store
        .now()
        .plus(Duration::from_secs((role.activation_max_minutes + 1) * 60));
    remote::issue_token(store, config, row, &route, &token, expires, account)?;
    let worktree = activation_dir(charter_path, &row.role, &config.jobs.state);
    std::fs::create_dir_all(&worktree)
        .map_err(|error| format!("{}: {error}", worktree.display()))?;
    let auto_mode_settings = tool_settings(config, &worktree, role.compaction_hooks, tool)?;
    let mut spec = activation_spec(
        worktree,
        text,
        ActivationJob {
            warm_up: false,
            outputs: None,
            id: row.id,
            model: name.clone(),
            // The engine stops it at `activation_max_minutes`; the
            // supervisor's limit, a minute later, holds while yardd is down.
            timeout_ms: (role.activation_max_minutes + 1) * 60_000,
            token,
            compact_window_tokens: role.compact_window_tokens,
            command_output_max_chars: role.command_output_max_chars,
            prompt_cache: prompt_cache.clone(),
            role_tools: role.tools.clone(),
            auto_mode_settings,
            owner_messages,
        },
    );
    // A resume that fails starts fresh, from the full brief.
    let held_event = session.as_ref().and_then(|held| held.shown_event);
    let adopted = adopt
        .as_ref()
        .map(|(run, _)| run.stable_hash.clone().unwrap_or_default());
    // What a resume prompt goes on from: `before` in session `held`.
    let resuming = |before: &Activation, held: &crate::store::RoleSession| {
        // A session from before the cursor was kept has read the store up to
        // its last start.
        let cursor = match held.shown_seq {
            Some(seq) => seq,
            None => store
                .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                .map_err(|error| error.to_string())?,
        };
        Ok::<_, String>(crate::brief::Resuming {
            id: before.id,
            end_reason: crate::cli::word(&before.end_reason).unwrap_or_default(),
            ended_at: before.ended_at.unwrap_or(before.queued_at),
            session: held.id,
            shown_seq: cursor,
            read_at: shown_seq,
            shown_event: held.shown_event,
            shown_action: store
                .shown_action(held, before)
                .map_err(|error| error.to_string())?,
            fixed_hash: held.fixed_hash.clone().or(before.stable_hash.clone()),
        })
    };
    // A resume prompt, saying as a brief does that its run is on a cheaper
    // model, then ending on the owner's words that follow it.
    let noted = wake_key.clone();
    let skills = RunSkills::due(
        store,
        subject,
        resume
            .as_ref()
            .map(|(before, ..)| before.id)
            .or(adopt.as_ref().map(|(run, _)| run.id)),
    )?;
    let close = |owners: &Owners, mut text: String| -> Result<String, String> {
        skills.append(&mut text);
        Ok(owners.close(note_cheaper(config, text, &noted)?))
    };
    let mut attempt = match resume {
        Some((before, session, from)) => {
            // A one-line prompt still carries the met commitments no cleanly
            // ended run was told of (section 2a, D-1475-1).
            let with_met = |line: String| -> Result<String, String> {
                let availability =
                    crate::owner_availability::line(store).map_err(|error| error.to_string())?;
                let line = format!("{availability}\n\n{line}");
                let met = crate::brief::met_part(store, &row.role, &role)
                    .map_err(|error| error.to_string())?;
                Ok(match met.is_empty() {
                    true => line,
                    false => format!("{line}\n\n{met}"),
                })
            };
            // Set when the session gets only the one line: it saw nothing new.
            let mut one_line = session.is_none().then(|| before.clone());
            let (prompt, listed, owners) = match session {
                None => {
                    let line = match stopped.as_deref() {
                        Some(reason) => crate::brief::stopped_prompt(subject, row.ticket, reason),
                        None => crate::brief::unsettled_prompt(subject, row.ticket),
                    };
                    if let Some(earlier) = before.session_id {
                        store
                            .record_sent_posts(earlier, before.id)
                            .map_err(|error| error.to_string())?;
                    }
                    // Posts for the role's information that no run was shown
                    // are in its next run, this one: the usual resume prompt
                    // then follows the line, and the cursor moves.
                    let informs = !subject.kind.own_brief()
                        && !store
                            .unshown_fyi(&row.role, shown_seq)
                            .map_err(|error| error.to_string())?
                            .is_empty();
                    // The earlier run's own session, which this restart may
                    // not share, says what its conversation holds and what
                    // it did not take.
                    match before.session_id {
                        Some(earlier)
                            if informs
                                || Owners::has_undelivered(store, subject, earlier)
                                    .map_err(|error| error.to_string())? =>
                        {
                            let held = store
                                .role_session(earlier)
                                .map_err(|error| error.to_string())?;
                            let last = resuming(before, &held)?;
                            let (prompt, listed, owners) = crate::brief::resume_prompt_shown(
                                store, &row.role, &role, &brief, subject, &last,
                            )
                            .map_err(|error| error.to_string())?;
                            one_line = None;
                            let prompt = format!("{line}\n\n{prompt}");
                            (close(&owners, prompt)?, listed, owners)
                        }
                        Some(earlier) => {
                            let owners = Owners::unread(store, &row.role, earlier)
                                .map_err(|error| error.to_string())?;
                            (close(&owners, with_met(line)?)?, held_event, owners)
                        }
                        None => (
                            close(&Owners::default(), with_met(line)?)?,
                            held_event,
                            Owners::default(),
                        ),
                    }
                }
                Some(session) => {
                    // What the last run was sent while it ran is in its
                    // conversation, as what its prompts gave is.
                    store
                        .record_sent_posts(session.id, before.id)
                        .map_err(|error| error.to_string())?;
                    let last = resuming(before, session)?;
                    // The restart of a stopped run is sent one line when it
                    // missed nothing: no event on the subject while it ran
                    // or queued, no write to the store after its cursor (a
                    // decision another session recorded included). Else the
                    // usual resume prompt follows the line.
                    let line = stopped
                        .as_deref()
                        .map(|reason| crate::brief::stopped_prompt(subject, row.ticket, reason));
                    let unseen = line.is_some()
                        && (before.again
                            || Owners::has_undelivered(store, subject, session.id)
                                .map_err(|error| error.to_string())?
                            || match (row.ticket, session.shown_event) {
                                (Some(ticket), Some(shown)) => store
                                    .last_event_but(ticket, &[])
                                    .map_err(|error| error.to_string())?
                                    .is_some_and(|event| event.seq > shown),
                                _ => false,
                            }
                            || (row.ticket.is_some()
                                && !store
                                    .role_actions(
                                        &row.role,
                                        Some(session.id),
                                        row.ticket,
                                        Some(last.shown_action),
                                        None,
                                    )
                                    .map_err(|error| error.to_string())?
                                    .is_empty())
                            || !store
                                .edited_session_posts(session.id)
                                .map_err(|error| error.to_string())?
                                .is_empty()
                            || !store
                                .posts_unread(session.id)
                                .map_err(|error| error.to_string())?
                                .is_empty()
                            || !store
                                .written_after(last.shown_seq)
                                .map_err(|error| error.to_string())?
                                .is_empty());
                    match line {
                        Some(line) if !unseen => {
                            one_line = Some(before.clone());
                            (
                                close(&Owners::default(), with_met(line)?)?,
                                held_event,
                                Owners::default(),
                            )
                        }
                        line => {
                            let (prompt, listed, owners) = crate::brief::resume_prompt_shown(
                                store, &row.role, &role, &brief, subject, &last,
                            )
                            .map_err(|error| error.to_string())?;
                            let mut prompt = match line {
                                Some(line) => format!("{line}\n\n{prompt}"),
                                None => prompt,
                            };
                            let mut owners = owners;
                            if let Some(from) = repick_from {
                                say_repicked(
                                    store,
                                    config,
                                    &row.role,
                                    from,
                                    (&mut prompt, &mut owners),
                                )?;
                            }
                            (close(&owners, prompt)?, listed, owners)
                        }
                    }
                }
            };
            // The cursor moves only to an event the prompt lists.
            Some((
                before.id,
                from,
                prompt,
                listed.or(session.as_ref().and_then(|held| held.shown_event)),
                one_line,
                owners,
            ))
        }
        // The adopt prompt lists no events: the cursor stays where it was.
        None => match adopt {
            Some((run, from)) => Some((
                run.id,
                from,
                close(&brief.owners, crate::standup::adopt_prompt(run.id, &brief))?,
                session.as_ref().and_then(|s| s.shown_event),
                None,
                brief.owners.clone(),
            )),
            None => None,
        },
    };
    // The owner's words move a run to the role's `model` when its prompt
    // gives one for the first time, judged now that the prompt is built. In
    // an owner's thread they are what the cheaper model is there for.
    if wake_key != wake_model::NORMAL
        && !wake_key.starts_with(wake_model::OWNER_THREAD)
        && move_up_on_owner_words(
            store,
            config,
            &role,
            row.id,
            &row.role,
            normal,
            &reason,
            attempt
                .as_ref()
                .map(|(_, _, prompt, _, _, owners)| (prompt.as_str(), owners)),
            (&brief.posts, &brief.owners),
            &mut spec,
        )?
    {
        // Another model: a fresh start from the full brief.
        attempt = None;
        wake_key = wake_model::NORMAL.to_string();
    }
    keep_model_note(store, config, row.id, &wake_key, &mut spec.brief)?;
    let resumed = attempt.and_then(|(from_id, from, prompt, event, one_line, owners)| {
        // The one line shows no decision: the session has read what the
        // earlier activation had, no more. The horizon moves before the
        // resumed job can run a command, and goes back if it never runs.
        let prior = match &one_line {
            Some(before) => match store.carry_seen(row.id, before.id) {
                Ok(prior) => Some(prior),
                Err(error) => {
                    eprintln!(
                        "yardd: resuming A-{from_id} for A-{}: {error}; starting it fresh",
                        row.id
                    );
                    return None;
                }
            },
            None => None,
        };
        // Its own owner posts, not the ones a fresh start is given.
        let mut resumed = spec.clone();
        if let Some(activation) = &mut resumed.activation {
            activation.owner_messages = owners.texts();
        }
        match store.heed_remover(jobs.resume(&key, &from, &resumed, &prompt)) {
            Ok(handle) => Some((handle, prompt, event, one_line, owners)),
            Err(error) => {
                eprintln!(
                    "yardd: resuming A-{from_id} for A-{}: {error}; starting it fresh",
                    row.id
                );
                if let Some(prior) = prior
                    && let Err(error) = store.restore_seen(row.id, prior)
                {
                    eprintln!(
                        "yardd: A-{}: restoring its decision horizon: {error}",
                        row.id
                    );
                }
                None
            }
        }
    });
    // An adopted improve conversation holds the run's fixed part, not this
    // brief's: a later turn sends this one as changed.
    let fixed_hash = match (&resumed, adopted) {
        (Some(_), Some(hash)) => hash,
        _ => brief.fixed_record(),
    };
    let fresh = resumed.is_none();
    let (handle, mut shown, mut revisions, shown_event, one_line, owners, given) = match resumed {
        Some((handle, prompt, event, one_line, owners)) => {
            store
                .set_activation_resumed(row.id)
                .map_err(|error| error.to_string())?;
            (
                handle,
                crate::brief::shown_posts(&prompt),
                crate::brief::delivered_post_revisions(store, &prompt)
                    .map_err(|error| error.to_string())?,
                event,
                one_line,
                owners,
                prompt,
            )
        }
        None => (
            store
                .heed_remover(jobs.start(&key, &spec))
                .map_err(|error| error.to_string())?,
            brief.posts.clone(),
            crate::brief::delivered_post_revisions(store, &spec.brief)
                .map_err(|error| error.to_string())?,
            brief.shown_event,
            None,
            brief.owners.clone(),
            spec.brief.clone(),
        ),
    };
    for message in &owners.below {
        if !shown.contains(&message.post) {
            shown.push(message.post);
        }
    }
    record_decision_revisions(store, &given, &mut revisions)?;
    revisions.extend(owners.revisions());
    store
        .set_activation_handle(row.id, &handle.0)
        .map_err(|error| error.to_string())?;
    skills.record(store, row.id, fresh.then_some(&brief.skills_given))?;
    // The job is launched: this is a restart of what a failed-activation
    // alert was about.
    store
        .activation_restarted(row.id)
        .map_err(|error| error.to_string())?;
    if let Some(session) = &session {
        record_session_prompt(
            store,
            session,
            SessionPrompt {
                activation: row.id,
                wake_key: &wake_key,
                revisions: &revisions,
                fresh,
                owners: &owners,
                one_line: one_line.as_ref(),
                cursor: (shown_seq, shown_action),
                fixed_hash,
                shown_event,
                handle: &handle.0,
            },
        )?;
    }
    // The met commitments this run was told of, used up if it ends cleanly.
    let listed: Vec<i64> = store
        .unlisted_met(&row.role)
        .map_err(|error| error.to_string())?
        .iter()
        .filter(|commitment| given.contains(&crate::brief::met_line(commitment)))
        .map(|commitment| commitment.id)
        .collect();
    store
        .record_met_listings(row.id, &listed)
        .map_err(|error| error.to_string())?;
    // The role has the posts its brief or prompt shows once its job runs.
    store
        .pick_up(&row.role, &shown)
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// How long the prompt cache of the harness serving `model` keeps a
/// session after its last turn, including any configured override.
pub(super) fn cache_ttl(config: &Config, model: &str) -> Duration {
    config.harness_for(model).map_or_else(
        || Duration::from_secs(harness::Driver::default_cache_ttl_secs("")),
        |(name, table)| table.cache_ttl(name),
    )
}

/// The skills a run's thread carries (docs/design/skills.md): all of them for
/// a fresh start, and after a resume only those the conversation has not had.
struct RunSkills {
    held: HeldSkills,
    new: DueSkills,
}

impl RunSkills {
    /// What a run is due, where `from` is the run whose conversation it goes on.
    fn due(store: &Store, subject: Subject, from: Option<i64>) -> Result<Self, String> {
        let text = |error: crate::store::StoreError| error.to_string();
        let roots =
            crate::brief::skill_threads(store, subject).map_err(|error| error.to_string())?;
        let held = match from {
            Some(from) => store.held_skills(from, false).map_err(text)?,
            None => Default::default(),
        };
        let new = store.skills_due(&roots, &held).map_err(text)?;
        Ok(Self { held, new })
    }

    fn append(&self, prompt: &mut String) {
        if !self.new.text.is_empty() {
            *prompt = format!("{prompt}\n\n{}", self.new.text.trim_end());
        }
    }

    /// Records what the launched run's conversation now holds: for a fresh
    /// start, what its brief included.
    fn record(&self, store: &Store, run: i64, fresh: Option<&HeldSkills>) -> Result<(), String> {
        let had = match fresh {
            Some(given) => given.clone(),
            None => &self.held | &self.new.given,
        };
        store
            .record_skills(run, &had)
            .map_err(|error| error.to_string())
    }
}

/// The `improve` run of stand-up `standup` whose conversation `name`'s
/// stand-up turn goes on from, with its job: the role's newest ended run,
/// when it ended `settled` and its harness last ran it within the cache TTL
/// of the harness serving `model`, on that model and harness, with a job
/// the runner can resume and, without the compaction hooks, a last turn of
/// at most half the window (section 4). None otherwise: the turn starts
/// fresh.
fn improve_to_adopt(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    role: &crate::config::Role,
    standup: i64,
    name: &str,
    model: &crate::config::Model,
) -> Result<Option<(Activation, JobHandle)>, String> {
    let Some(run) = store
        .standup_improve_run(standup, name)
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    // Five minutes when the run recorded `5m`, whatever the role sets now;
    // else the harness's (section 1).
    let ttl = crate::session_age::recorded_lifetime(run.prompt_cache.as_deref())
        .unwrap_or_else(|| cache_ttl(config, &model.model));
    let past_half = match role.compaction_hooks {
        false => store
            .activation_last_context(run.id)
            .map_err(|error| error.to_string())?
            .is_none_or(|context| context > role.compact_window_tokens / 2),
        true => false,
    };
    let Some(handle) = run.handle.clone().map(JobHandle) else {
        return Ok(None);
    };
    // The harness's last turn, as its supervisor wrote the job's end: not
    // `run.ended_at`, which is when `yardd` read the end, later after a
    // restart. Unknown is not warm.
    let warm = jobs
        .finished_at(&handle)
        .is_some_and(|at| at.plus(ttl) >= store.now());
    let adopt = run.end_reason == Some(EndReason::Settled)
        && warm
        && jobs.same_harness(&handle, &model.model)
        && !past_half
        && run.model.as_deref() == Some(model.recorded().as_str())
        && jobs.can_resume(&handle);
    Ok(adopt.then_some((run, handle)))
}
