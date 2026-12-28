//! Which of a role's models a run starts on (`docs/design/roles.md`,
//! section 10, "The model of a session"): the wake's key, the session's
//! stored one, and the owner's words the prompt gives for the first time.
//!
//! Holds: The rules for models by wake reason.
//!
//! Edit it for: Which `wake_models` entry a wake takes, or when a session
//! moves to the role's `model`. What the store keeps for it is in
//! `store/wake_models.rs`.

use crate::brief::Owners;
use crate::config::{Model, Role};
use crate::store::{
    Activation, PostKind, Store, StoreError, Subject, SubjectKind, SweepItem, Wake,
};
use crate::types::Tier;

/// The key a session holds once it is on the role's `model`.
pub(super) const NORMAL: &str = "normal";

/// What starts the key of a session on a `[roles.<name>.owner_threads]`
/// entry.
pub(super) const OWNER_THREAD: &str = "owner.";

/// The model a run starts on and the key its session holds from then on.
pub(super) struct Choice<'a> {
    pub(crate) model: &'a Model,
    pub(crate) key: String,
    /// The root of the owner's thread, when its rules picked the model.
    pub(crate) thread: Option<i64>,
    /// Those rules picked the normal model for work that needs it.
    pub(crate) required: bool,
}

/// The choice for `row`. Its session's key is that of the first of
/// `sessions` that holds one, none before its first run. `normal` is the
/// role's `model`.
pub(super) fn choose<'a>(
    store: &Store,
    role: &'a Role,
    row: &Activation,
    subject: Subject,
    sessions: [Option<i64>; 2],
    normal: &'a Model,
) -> Result<Choice<'a>, String> {
    let on_normal = || Choice {
        model: normal,
        key: NORMAL.to_string(),
        thread: None,
        required: false,
    };
    let session_key = session_key(store, sessions).map_err(|error| error.to_string())?;
    let session_key = session_key.as_deref();
    // A run that takes over from a cheaper one is the normal model's.
    let handed = store
        .hand_over(row.id)
        .map_err(|error| error.to_string())?
        .handed_from;
    let on_thread_entry = session_key.is_some_and(|key| key.starts_with(OWNER_THREAD));
    if (role.owner_threads.is_some() || on_thread_entry)
        && let Some(root) = thread_of(store, row, subject)?
    {
        let required = handed.is_none() && needs_normal(store, row, subject)?;
        let entry = match handed.is_some() || required {
            true => None,
            false => {
                let session = (row.session_id, row.id);
                thread_entry(store, role, &row.role, session, root, session_key, normal)
                    .map_err(|error| error.to_string())?
            }
        };
        let choice = match entry {
            Some((model, key)) => Choice {
                model,
                key,
                ..on_normal()
            },
            None => on_normal(),
        };
        return Ok(Choice {
            thread: Some(root),
            required,
            ..choice
        });
    }
    if on_thread_entry {
        return Ok(on_normal());
    }
    if role.wake_models.entries().is_empty() || session_key == Some(NORMAL) || handed.is_some() {
        return Ok(on_normal());
    }
    // A wake with no entry, or one naming the normal model, needs it.
    let Some(wake) = wake_key(store, role, row, subject)? else {
        return Ok(on_normal());
    };
    // A part of the shared sweep goes by all its members' keys.
    if let (Some(Wake::Sweep), Some(batch)) = (subject.wake, subject.id) {
        return Ok(match part_choice(store, role, &row.role, batch, normal)? {
            Some((model, _)) => Choice {
                model,
                key: wake,
                ..on_normal()
            },
            None => on_normal(),
        });
    }
    if cheaper(role, &wake, normal).is_none() {
        return Ok(on_normal());
    }
    // A session keeps the model its first wake gave it.
    let key = session_key.map_or(wake, str::to_string);
    Ok(match cheaper(role, &key, normal) {
        Some(model) => Choice {
            model,
            key,
            ..on_normal()
        },
        None => on_normal(),
    })
}

/// The root of the owner's thread `row` runs in, when it is in one.
fn thread_of(store: &Store, row: &Activation, subject: Subject) -> Result<Option<i64>, String> {
    let in_thread = matches!(subject.kind, SubjectKind::Post | SubjectKind::Topic);
    match subject.id {
        Some(id) if in_thread && row.ticket.is_none() && row.standup.is_none() => store
            .owner_thread_root(id)
            .map_err(|error| error.to_string()),
        _ => Ok(None),
    }
}

/// Whether `row`, a run in an owner's thread, is work for the normal model:
/// the owner's answer or decision, a decision to ratify or a second review.
fn needs_normal(store: &Store, row: &Activation, subject: Subject) -> Result<bool, String> {
    let failed = |error: StoreError| error.to_string();
    let Some(id) = subject.id else {
        return Ok(false);
    };
    Ok(
        (subject.kind == SubjectKind::Post && store.is_owner_ruling(id).map_err(failed)?)
            || store
                .post_needs_normal_model(id, &row.role)
                .map_err(failed)?,
    )
}

/// The cheaper model and session key of `row`, in the owner's thread of
/// `root`: none when the thread is on the normal model. A thread new to the
/// role takes the entry `start` names; a session keeps the entry it took.
fn thread_entry<'a>(
    store: &Store,
    role: &'a Role,
    name: &str,
    // The run's session, and the run's own id.
    (session, run): (Option<i64>, i64),
    root: i64,
    session_key: Option<&str>,
    normal: &Model,
) -> Result<Option<(&'a Model, String)>, StoreError> {
    let Some(setting) = &role.owner_threads else {
        return Ok(None);
    };
    if store.thread_moved(name, root)? {
        return Ok(None);
    }
    let entry = match session_key {
        Some(key) => key.strip_prefix(OWNER_THREAD),
        None => {
            let existing = match session {
                Some(session) => store.session_predates_owner_threads(session, run)?,
                None => false,
            };
            (!existing).then_some(setting.start.as_str())
        }
    };
    Ok(entry.and_then(|name| {
        setting
            .entries()
            .into_iter()
            .find(|(key, _)| *key == name)
            .and_then(|(_, step)| step.get(Tier::Normal).first())
            .filter(|model| model.recorded() != normal.recorded())
            .map(|model| (model, format!("{OWNER_THREAD}{name}")))
    }))
}

/// The model the next run of `name` in the owner's thread of `root` takes,
/// when it needs no more than the thread does. `session` is the one `name`
/// has for the thread.
pub(crate) fn next_thread_model<'a>(
    store: &Store,
    role: &'a Role,
    name: &str,
    root: i64,
    session: Option<i64>,
    normal: &'a Model,
) -> Result<&'a Model, StoreError> {
    let key = session_key(store, [session, None])?;
    // No run has id 0: every run of the session counts as an earlier one.
    let entry = thread_entry(
        store,
        role,
        name,
        (session, 0),
        root,
        key.as_deref(),
        normal,
    )?;
    Ok(entry.map_or(normal, |(model, _)| model))
}

/// The model of the entry `key`, when it is set and is not `normal`.
fn cheaper<'a>(role: &'a Role, key: &str, normal: &Model) -> Option<&'a Model> {
    role.wake_models
        .entries()
        .into_iter()
        .find(|(entry, _)| entry == key)
        .and_then(|(_, step)| step.get(Tier::Normal).first())
        .filter(|model| model.recorded() != normal.recorded())
}

/// The cheaper model part `batch` of the shared sweep runs on, when the key
/// of every member that may leave the role's model names the same one, and
/// the members added with `--normal-model`, which leave the part for a run of
/// their own on the role's model.
pub(super) fn part_choice<'a>(
    store: &Store,
    role: &'a Role,
    role_name: &str,
    batch: i64,
    normal: &Model,
) -> Result<Option<(&'a Model, Vec<SweepItem>)>, String> {
    let failed = |error: StoreError| error.to_string();
    if store.part_is_normal(batch).map_err(failed)? {
        return Ok(None);
    }
    let (mut marked, mut others) = (Vec::new(), Vec::new());
    for item in store.current_sweep_items(batch).map_err(failed)? {
        let required = match &item {
            SweepItem::Post(post) | SweepItem::Alert(post) => store
                .post_needs_normal_model(*post, role_name)
                .map_err(failed)?,
            _ => item.normal_model(),
        };
        if required {
            marked.push(item);
        } else {
            others.push(item);
        }
    }
    let mut models = others
        .iter()
        .map(|item| cheaper(role, &item.wake_key(), normal));
    let Some(Some(first)) = models.next() else {
        return Ok(None);
    };
    Ok(models
        .all(|model| model.is_some_and(|model| model.recorded() == first.recorded()))
        .then_some((first, marked)))
}

/// The reason of this run, independently of its model or cache settings.
pub(super) fn run_reason(
    store: &Store,
    row: &Activation,
    subject: Subject,
) -> Result<String, String> {
    let failed = |error: StoreError| error.to_string();
    // The improve runs of one tick are stamped with their stand-up, and are
    // still `improve`.
    if subject.kind == SubjectKind::Improve {
        return Ok("improve".into());
    }
    if row.standup.is_some() {
        return Ok("standup".into());
    }
    if let (SubjectKind::Post, Some(id)) = (subject.kind, subject.id) {
        // The alert or its reminder itself. A run in its thread is `topic`.
        if store.post_is_second_review(id).map_err(failed)? {
            return Ok("second_review".into());
        }
        // An answer or decision in a thread wakes under its own post. A
        // decision replies to a post there and carries no topic of its own.
        let post = store.post(id).map_err(failed)?;
        if post.topic.is_some() || (post.kind == PostKind::Decision && post.reply_to.is_some()) {
            return Ok("topic".into());
        }
    }
    Ok(match (subject.kind, subject.id, subject.wake) {
        (SubjectKind::Post, _, _) => "post".into(),
        (SubjectKind::Topic, _, _) => "topic".into(),
        (SubjectKind::Alerts, _, _) => "alert".into(),
        (SubjectKind::Status, _, _) => "status".into(),
        // No `wake_cache` key: `status` is the note's own run (D-1797-2).
        (SubjectKind::StatusPrep, _, _) => "status_prep".into(),
        (SubjectKind::Park, Some(seq), _) => {
            let event = crate::brief::park_event(store, seq).map_err(|e| e.to_string())?;
            crate::store::stop_reason(&event.name, &event.payload)
                .map(|r| format!("park.{r}"))
                .unwrap_or_else(|| "unknown".into())
        }
        (SubjectKind::Due, _, Some(Wake::Post | Wake::Event | Wake::Ticket)) => "wake_on".into(),
        // One of only alerts, only reminders or only stops with one reason is
        // what it is without the shared sweep; a mixed one has its own.
        (SubjectKind::Due, Some(batch), Some(Wake::Sweep)) => {
            let mut keys = store
                .current_sweep_items(batch)
                .map_err(failed)?
                .iter()
                .map(SweepItem::wake_key)
                .collect::<Vec<_>>();
            keys.dedup();
            match keys.as_slice() {
                [one] => one.to_string(),
                _ => "sweep".into(),
            }
        }
        (SubjectKind::Due, _, _) => "reminder".into(),
        _ => "unknown".into(),
    })
}

/// The `wake_models` key of the wake that queued `row`, or `None` for one
/// that always runs on the role's `model`.
fn wake_key(
    store: &Store,
    role: &Role,
    row: &Activation,
    subject: Subject,
) -> Result<Option<String>, String> {
    let failed = |error: StoreError| error.to_string();
    if row.standup.is_some()
        || subject.kind == SubjectKind::Improve
        || store.activation_owner_caused(row.id).map_err(failed)?
    {
        return Ok(None);
    }
    let asks_more = |post| {
        store
            .post_needs_normal_model(post, &row.role)
            .map_err(failed)
    };
    let marked = |commitment| {
        store
            .commitment(commitment)
            .map(|commitment| commitment.normal_model)
            .map_err(failed)
    };
    let key = |key: &str| Some(key.to_string());
    Ok(match (subject.kind, subject.id) {
        (SubjectKind::Improve, _) | (_, None) => None,
        (SubjectKind::StatusPrep, Some(id))
            if store.status_prep_has_denied(id).map_err(failed)? =>
        {
            None
        }
        (SubjectKind::StatusPrep, _) => key("status_prep"),
        (SubjectKind::Alerts, _) => key("alert"),
        (SubjectKind::Status, _) => key("status"),
        (SubjectKind::Post | SubjectKind::Topic, Some(id)) => match asks_more(id)? {
            true => None,
            false if subject.kind == SubjectKind::Topic && role.wake_models.topic.is_some() => {
                key("topic")
            }
            false => key("post"),
        },
        (SubjectKind::Park, Some(seq)) => {
            let event = crate::brief::park_event(store, seq).map_err(|error| error.to_string())?;
            crate::store::stop_reason(&event.name, &event.payload)
                .map(|reason| format!("park.{reason}"))
        }
        (SubjectKind::Due, Some(id)) => match subject.wake {
            None => match marked(id)? {
                true => None,
                false => key("reminder"),
            },
            // `id` is the due post a repeating commitment's fire wrote.
            Some(Wake::Fire) => match store.fire_commitment(id).map_err(failed)? {
                Some(commitment) if commitment.normal_model => None,
                _ => key("reminder"),
            },
            Some(Wake::Reminders) => {
                let batch = store.current_reminders(id).map_err(failed)?;
                match batch.iter().any(|commitment| commitment.normal_model) {
                    true => None,
                    false => key("reminder"),
                }
            }
            Some(Wake::Sweep) => store
                .current_sweep_items(id)
                .map_err(failed)?
                .iter()
                .find(|item| !item.normal_model())
                .map(|item| item.wake_key().to_string()),
            Some(Wake::Post) => match asks_more(id)? {
                true => None,
                false => key("wake_on"),
            },
            Some(Wake::Event | Wake::Ticket) => key("wake_on"),
        },
    })
}

/// Whether the prompt `text` gives an owner's post that no session of `role`
/// was given before: among `shown`, the posts of its text, those it
/// delivers, and the owner's own messages.
pub(super) fn gives_new_owner_words(
    store: &Store,
    role: &str,
    shown: Vec<i64>,
    text: &str,
    owners: &Owners,
) -> Result<bool, String> {
    let failed = |error: StoreError| error.to_string();
    let revisions =
        crate::brief::delivered_post_revisions(store, text).map_err(|error| error.to_string())?;
    let mut posts = shown;
    posts.extend(crate::brief::shown_decision_posts(store, text).map_err(failed)?);
    posts.extend(revisions.iter().map(|(post, _)| *post));
    posts.extend(owners.revisions().iter().map(|(post, _)| *post));
    posts.sort_unstable();
    posts.dedup();
    for id in posts {
        let post = store.post(id).map_err(failed)?;
        if store.owners_own(&post).map_err(failed)?
            && store.post_new_to_role(role, id).map_err(failed)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The key the first of `sessions` that holds one holds.
fn session_key(store: &Store, sessions: [Option<i64>; 2]) -> Result<Option<String>, StoreError> {
    for id in sessions.into_iter().flatten() {
        let key = store.session_wake_key(id)?;
        if key.is_some() {
            return Ok(key);
        }
    }
    Ok(None)
}
