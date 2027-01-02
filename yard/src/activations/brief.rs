//! Building and restoring activation briefs and their handoffs.
//!
//! Edit this module when a run’s brief, restored context, or handoff changes.

use super::{note_cheaper, wake_model};
use std::path::Path;
use std::time::Duration;

use crate::brief::Owners;
use crate::config::Config;
use crate::session_age::Verdict;
use crate::store::{Activation, Store, Subject, SubjectKind};

/// The brief `name` gets for `subject` from the store as it is now, with
/// `owners` given as messages of their own and `read_at` the `shown_seq` its
/// prompt will record. `turn` is whether it is for a stand-up's run.
#[cfg(test)]
#[allow(clippy::too_many_arguments)] // what one brief is built from, each named at the call
pub(crate) fn brief_of(
    store: &Store,
    config: &Config,
    name: &str,
    charter_path: &Path,
    subject: Subject,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
    turn: bool,
) -> Result<crate::brief::Brief, String> {
    let names = crate::skills::names(config);
    brief_with_pack(
        store,
        config,
        name,
        charter_path,
        subject,
        carried,
        owners,
        read_at,
        turn,
        names.as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
fn brief_with_pack(
    store: &Store,
    config: &Config,
    name: &str,
    charter_path: &Path,
    subject: Subject,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
    turn: bool,
    pack_names: Option<&[String]>,
) -> Result<crate::brief::Brief, String> {
    let role = config.role(name);
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let charter = read(charter_path)?;
    let single_charter = if turn || subject.kind.own_brief() {
        config.single_frame_charter(name, &charter)?
    } else {
        charter.clone()
    };
    // Read each brief, so an owner's edit is in the next one.
    let authority = config.authority.read()?;
    // Every run reads the names, its own brief or not (roles.md section 6).
    let owned = crate::brief::role_names(store, config).map_err(|error| error.to_string())?;
    let names: Vec<(&str, &str)> = owned
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let mut brief = match subject.kind {
        // The self-improvement run has its own brief (section 4).
        SubjectKind::Improve => {
            let preamble = crate::briefs::with_role_names(
                &config.jobs.briefs,
                &names,
                &crate::briefs::improve_preamble(&config.jobs.briefs)?,
            )?;
            crate::improve::build(store, name, &role, &preamble, &authority, &single_charter)
        }
        // The status note has its own brief, ending on the facts pack.
        SubjectKind::Status => crate::status_note::build(
            store,
            &config.jobs.briefs,
            &role,
            subject.id.unwrap_or_default(),
            &names,
            &authority,
            &single_charter,
        ),
        _ => {
            let preamble =
                crate::briefs::activation_preamble(&config.jobs.briefs, &names, pack_names)?;
            let triage = crate::brief::triage_for(store, config, name, subject)?;
            let mut brief = crate::brief::build_carrying(
                store,
                name,
                &role,
                subject,
                &preamble,
                &authority,
                &single_charter,
                &triage,
                carried,
                owners,
                read_at,
                turn,
            )
            .map_err(|error| error.to_string())?;
            if !turn {
                shared_layout(config, name, &charter, &mut brief)?;
            }
            Ok(brief)
        }
    }?;
    let line = crate::owner_availability::line(store).map_err(|error| error.to_string())?;
    let at = brief
        .parts
        .iter()
        .position(|part| part.name == "The ask")
        .unwrap_or_else(|| brief.parts.len().saturating_sub(1));
    brief.parts.insert(
        at,
        crate::brief::Part {
            name: "Owner availability",
            budget: line.len() + 2,
            text: format!("{line}\n\n"),
        },
    );
    add_preflight(config, name, subject.kind, turn, &mut brief);
    Ok(brief)
}

/// Add live role access after the cached fixed frame, never to a job brief.
pub(crate) fn add_preflight(
    config: &Config,
    name: &str,
    kind: SubjectKind,
    turn: bool,
    brief: &mut crate::brief::Brief,
) {
    if kind == SubjectKind::Status {
        return;
    }
    let restricted = kind == SubjectKind::Improve || turn;
    let repos: Vec<&str> = config
        .repos
        .keys()
        .filter(|repo| config.role_gh_repo(name, repo))
        .map(String::as_str)
        .collect();
    let repos = if restricted {
        "none (unavailable in this activation)".to_string()
    } else if repos.is_empty() {
        "none".to_string()
    } else {
        repos.join(", ")
    };
    let workflows = if restricted {
        "unavailable in this activation"
    } else if config
        .grants(name)
        .is_some_and(|grants| grants.contains(&crate::config::Grant::Workflows))
    {
        "granted"
    } else {
        "not granted"
    };
    let text = format!(
        "\nPreflight: authenticated gh repos: {repos}; workflows: {workflows}; table discovery: `yard query --schema`.\n\n"
    );
    let mut bytes = 0;
    let at = brief
        .parts
        .iter()
        .position(|part| {
            if bytes == brief.stable_bytes {
                return true;
            }
            bytes += part.text.len();
            false
        })
        .unwrap_or(brief.parts.len());
    brief.parts.insert(
        at,
        crate::brief::Part {
            name: "Preflight",
            budget: text.len(),
            text,
        },
    );
}

/// Apply the shared layout to an ordinary activation or its preview.
pub(crate) fn shared_layout(
    config: &Config,
    name: &str,
    charter: &str,
    brief: &mut crate::brief::Brief,
) -> Result<(), String> {
    let Some((common, member)) = config.shared_charter_parts(name, charter)? else {
        return Ok(());
    };
    let budget = config.role(name).charter_max_bytes;
    let shared_part = crate::brief::Part {
        name: "Shared charter",
        text: common,
        budget,
    };
    let role_part = crate::brief::Part {
        name: "Role",
        text: member,
        budget,
    };
    if shared_part.text.len() + role_part.text.len() > budget {
        return Err("shared charter and role part exceed charter_max_bytes".to_string());
    }
    brief.parts[2] = shared_part;
    brief.parts.insert(3, role_part);
    brief.cache_bytes = Some(brief.parts[..3].iter().map(|part| part.text.len()).sum());
    brief.stable_bytes = brief.parts[..5].iter().map(|part| part.text.len()).sum();
    Ok(())
}

/// [`brief_of`] for `row`'s activation: a stand-up activation ends on the
/// stand-up's text and ask (section 4), at a start and after a compaction.
#[allow(clippy::too_many_arguments)] // `brief_of`'s, with the row
fn activation_brief(
    store: &Store,
    config: &Config,
    row: &Activation,
    charter_path: &Path,
    subject: Subject,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
) -> Result<crate::brief::Brief, String> {
    let pin = store
        .activation_skills(row.id)
        .map_err(|error| error.to_string())?;
    let names = match &pin {
        Some(pin) if pin.repo.is_empty() => None,
        Some(pin) => Some(
            pin.index()
                .skills
                .into_iter()
                .map(|skill| skill.name)
                .collect(),
        ),
        None => crate::skills::names(config),
    };
    let mut brief = brief_with_pack(
        store,
        config,
        &row.role,
        charter_path,
        subject,
        carried,
        owners,
        read_at,
        row.standup.is_some(),
        names.as_deref(),
    )?;
    if let Some(standup) = row.standup
        && subject.kind == SubjectKind::Topic
    {
        let read = |name: &str| {
            std::fs::read_to_string(config.jobs.briefs.join(name))
                .map_err(|error| error.to_string())
        };
        let text = read(crate::standup::BRIEF_FILE)?;
        let ask = read(crate::standup::ask_file(row.role == store.standup_chair()))?;
        let part = crate::standup::part(&text, &ask, standup, subject.id.unwrap_or_default())?;
        crate::standup::into_brief(&mut brief, part);
    }
    if let Some(pin) = pin
        && !pin.skills.is_empty()
    {
        let pack = crate::skills::Pack::at(config, &pin.repo);
        let text = pack.text(&pin);
        let mut section = std::fs::read_to_string(config.jobs.briefs.join("role-skills.md"))
            .map_err(|error| error.to_string())?;
        for (name, how, said) in text.skills {
            match how {
                crate::values::pipeline::SkillUse::Always => {
                    section.push_str(&format!(
                        "\n### Skill: {name}\n\n{}\n",
                        crate::brief::plain(said.trim_end())
                    ));
                }
                crate::values::pipeline::SkillUse::Useful => {
                    let word = if name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                    {
                        name.clone()
                    } else {
                        format!("'{}'", name.replace('\'', "'\\''"))
                    };
                    section.push_str(&format!("\n- `yard skill show {word}`: {said}\n"));
                }
            }
        }
        section.push('\n');
        brief.stable_bytes += section.len();
        // Shared charters cache the first three parts across roles. Skills
        // belong to the role-specific fixed frame, never that common prefix.
        let at = if brief.cache_bytes.is_some() { 3 } else { 0 };
        brief.parts.insert(
            at,
            crate::brief::Part {
                name: "Role skills",
                budget: section.len(),
                text: section,
            },
        );
    }
    // Every skill of the thread: this conversation starts from here.
    crate::brief::with_thread_skills(store, subject, brief).map_err(|error| error.to_string())
}

/// What `yard activation restore` prints for activation `id` after a
/// compaction (section 10): the brief as built now, with the subject header
/// in place of part 6, the sequence number the store was read at and the
/// record of the brief's fixed part the text carries
/// ([`crate::brief::Brief::fixed_record`]). It records nothing: the caller
/// records the compaction with [`restored`]
/// once the text has been printed, so a restore that never reached the
/// harness is not counted as one that did.
pub fn restore(store: &Store, config: &Config, id: i64) -> Result<(String, i64, String), String> {
    let row = store.activation(id).map_err(|error| error.to_string())?;
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let subject = Subject::parse(&row.subject).map_err(|error| error.to_string())?;
    // Taken before the brief reads the store, as at a start.
    let shown_seq = store.write_seq().map_err(|error| error.to_string())?;
    // One text and no messages after it: the owner's posts are whole in it.
    let owners = Owners::default();
    let brief = activation_brief(
        store,
        config,
        &row,
        charter_path,
        subject,
        None,
        owners,
        shown_seq,
    )?;
    let text = crate::brief::restore(store, &role, &brief, subject)
        .map_err(|error| error.to_string())?
        + &store
            .restore_tail(row.session_id)
            .map_err(|error| error.to_string())?;
    let cheaper = store
        .hand_over(id)
        .map_err(|error| error.to_string())?
        .wake_model;
    // Which note a cheaper run has: an owner's thread adds to the plain one.
    let picks = store.run_picks(id).map_err(|error| error.to_string())?;
    let picked_opus = picks.as_ref().is_some_and(|picks| {
        picks.picked
            && picks
                .normal
                .as_ref()
                .is_some_and(|normal| normal != &picks.opus)
            && row.model.as_deref().is_some_and(|model| {
                crate::ports::job_runner::live::model_id(model)
                    == crate::ports::job_runner::live::model_id(&picks.opus)
            })
    });
    let wake_key = match (
        cheaper,
        store
            .owner_thread_of(id)
            .map_err(|error| error.to_string())?,
    ) {
        (false, _) => wake_model::NORMAL,
        (true, Some(_)) if picked_opus => wake_model::PICKED_OPUS,
        (true, Some(_))
            if store
                .run_picks(id)
                .map_err(|error| error.to_string())?
                .is_some_and(|picks| picks.picked) =>
        {
            wake_model::PICKED
        }
        (true, Some(_)) => wake_model::OWNER_THREAD,
        (true, None) => "post",
    };
    let text = note_cheaper(config, text, wake_key)?;
    Ok((text, shown_seq, brief.fixed_record()))
}

/// Record the compaction of activation `id` that [`restore`]'s text put
/// state back after, with the context size before and after it from `hook`,
/// the hook's input as [`compaction_of`] reads it. True when it added the
/// record.
pub fn restored(
    store: &Store,
    id: i64,
    hook: &serde_json::Value,
    shown_seq: i64,
    fixed_hash: Option<&str>,
) -> Result<bool, String> {
    let (before, after, mark) = compaction_of(hook);
    store
        .record_compaction(&crate::store::Compaction {
            activation: id,
            before,
            after,
            mark,
            shown_seq,
            fixed_hash: fixed_hash.map(str::to_string),
        })
        .map_err(|error| error.to_string())
}

/// The context size before and after a compaction, and the harness's id
/// for it, from the `SessionStart` hook's input: its `before`, `after` and
/// `mark` when the caller has read them already, or else the last
/// `compact_boundary` line of the transcript at `transcript_path`
/// (`compactMetadata.preTokens` and `postTokens`), when no turn of the model
/// follows it. The mark is `turns:<n>`, the model's turns in the transcript:
/// the hook runs before the session's next turn, so every run for one
/// compaction sees the same count whether or not its boundary line is
/// written yet, and a later compaction, which needs a turn between, a
/// larger one. A hook input that leads to no transcript gives no mark, and
/// [`restored`] records no compaction for it.
pub fn compaction_of(hook: &serde_json::Value) -> (Option<u64>, Option<u64>, Option<String>) {
    let read = |value: &serde_json::Value| {
        (
            value["before"].as_u64(),
            value["after"].as_u64(),
            value["mark"].as_str().map(str::to_string),
        )
    };
    if hook.get("before").is_some() || hook.get("mark").is_some() {
        return read(hook);
    }
    let Some(path) = hook["transcript_path"].as_str() else {
        return (None, None, None);
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return (None, None, None);
    };
    let lines: Vec<&str> = text.lines().collect();
    let turns = lines
        .iter()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|line| line["type"] == "assistant")
        .count();
    let mark = Some(format!("turns:{turns}"));
    // The last boundary line, which is this compaction's only if no turn of
    // the model follows it: the hook runs before the session's next turn,
    // and when this compaction's own boundary is not written yet the last
    // one is an earlier compaction's, whose id and sizes are not this
    // one's.
    let boundary = lines.iter().enumerate().rev().find_map(|(at, line)| {
        line.contains("\"compact_boundary\"").then_some(())?;
        serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .map(|value| (at, value))
    });
    let current = boundary.filter(|(at, _)| {
        !lines[at + 1..]
            .iter()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .any(|line| line["type"] == "assistant")
    });
    match current {
        Some((_, line)) => {
            let meta = &line["compactMetadata"];
            (
                meta["preTokens"].as_u64(),
                meta["postTokens"].as_u64(),
                mark,
            )
        }
        None => (None, None, mark),
    }
}

/// What the session-age rule says of resuming role session `session`, whose
/// last turn ran on `was`, on the model `name` (`crate::session_age`).
#[allow(clippy::too_many_arguments)] // the previous and next turns and their scope
pub(super) fn session_age<'a>(
    store: &Store,
    config: &Config,
    session: Option<&crate::store::RoleSession>,
    ended_at: Option<crate::types::Timestamp>,
    was: Option<&'a str>,
    recorded: Option<&str>,
    name: &'a str,
    covered_owner_thread: bool,
) -> Result<Verdict, String> {
    let serving = |model: Option<&str>| model.and_then(|model| config.harness_for(model));
    let next = serving(Some(name));
    let ttl = next.map_or(
        Duration::from_secs(harness::Driver::default_cache_ttl_secs("")),
        |(harness, table)| table.cache_ttl(harness),
    );
    let size = match session {
        Some(session) => store
            .session_transcript(session.id)
            .map_err(|error| error.to_string())?,
        None => None,
    };
    // Only covered owner threads can keep a conversation across effort changes.
    let compare = |model: Option<&'a str>| {
        if covered_owner_thread {
            model.map(crate::ports::job_runner::live::model_id)
        } else {
            model
        }
    };
    Ok(crate::session_age::decide(
        &crate::session_age::LastTurn {
            model: compare(was),
            harness: serving(was).map(|(harness, _)| harness),
            at: session
                .and_then(|session| session.last_ended_at)
                .or(ended_at),
            size,
            lifetime: crate::session_age::recorded_lifetime(recorded),
        },
        &crate::session_age::NextTurn {
            model: compare(Some(name)),
            harness: next.map(|(harness, _)| harness),
            now: store.now(),
            ttl,
            max_tokens: config.jobs.role_resume_max_tokens,
        },
    ))
}

/// The handoff a role session started fresh for its size is sent: `before`'s
/// final text whole, and the unsettled findings of its ticket's PR. Also the
/// id of the activation whose final text the handoff carries whole, which the
/// brief then leaves out (`None` when the handoff carries no final text).
fn activation_handoff(store: &Store, before: &Activation) -> Result<(String, Option<i64>), String> {
    let final_text = before
        .log
        .as_deref()
        .and_then(|log| std::fs::read_to_string(log).ok())
        .unwrap_or_default();
    let carried = (!final_text.trim().is_empty()).then_some(before.id);
    let findings = match before.ticket {
        Some(ticket) => store
            .open_findings(ticket)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|finding| (finding.id.0, finding.body))
            .collect(),
        None => Vec::new(),
    };
    let label = format!("A-{}", before.id);
    let handoff = crate::session_age::handoff(Some((&label, &final_text)), &findings);
    Ok((handoff, carried))
}

/// What a run is told of the run `from` it takes over from (D-1777-1 point
/// 3, D-1777-2): that run's final text and open findings, what it left open,
/// and each message that arrived for the normal model, whole. The owner's
/// words are not in yard's text: their posts come back by id.
fn handed_over(
    store: &Store,
    config: &Config,
    from: i64,
) -> Result<(String, Option<i64>, Vec<i64>), String> {
    let read = |name| crate::briefs::shared(&config.jobs.briefs, name);
    let before = store.activation(from).map_err(|error| error.to_string())?;
    let (handoff, carried) = activation_handoff(store, &before)?;
    let hand = store.hand_over(from).map_err(|error| error.to_string())?;
    if !hand.forces_normal() {
        let (said, owner_posts) = repicked(store, config, from)?;
        return Ok((
            format!("{handoff}\n\n{said}").trim().to_string(),
            carried,
            owner_posts,
        ));
    }
    let mut parts = vec![handoff, read(crate::briefs::HANDED_UP_FILE)?];
    if let Some(why) = hand.hand_up {
        parts.push(read(crate::briefs::HANDED_UP_WHY_FILE)?.replace("{{why}}", &why));
    }
    let messages = store
        .handed_messages(from)
        .map_err(|error| error.to_string())?;
    let mut owner_posts = Vec::new();
    let mut others = Vec::new();
    if !messages.is_empty() {
        parts.push(read(crate::briefs::HANDED_UP_MESSAGES_FILE)?);
    }
    for (id, text) in messages {
        let post = store.post(id).map_err(|error| error.to_string())?;
        match store.owners_own(&post).map_err(|error| error.to_string())? {
            true if owner_posts.contains(&id) => {}
            true => owner_posts.push(id),
            false => others.push(text),
        }
    }
    if !owner_posts.is_empty() {
        let ids: Vec<String> = owner_posts.iter().map(|id| format!("P-{id}")).collect();
        parts
            .push(read(crate::briefs::HANDED_UP_OWNER_FILE)?.replace("{{posts}}", &ids.join(", ")));
    }
    parts.extend(others);
    let parts: Vec<&str> = parts
        .iter()
        .map(|part| part.trim_end())
        .filter(|part| !part.is_empty())
        .collect();
    Ok((parts.join("\n\n"), carried, owner_posts))
}

/// What the run that follows `from`'s changed pick is told of the messages
/// that run was sent and left, and the owner's posts among them.
pub(super) fn repicked(
    store: &Store,
    config: &Config,
    from: i64,
) -> Result<(String, Vec<i64>), String> {
    let mut posts: Vec<i64> = store
        .handed_messages(from)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    posts.dedup();
    let ids: Vec<String> = posts.iter().map(|id| format!("P-{id}")).collect();
    let said = crate::briefs::shared(&config.jobs.briefs, crate::briefs::REPICKED_FILE)?;
    Ok((
        said.replace("{{posts}}", &ids.join(", "))
            .trim_end()
            .to_string(),
        posts,
    ))
}

/// The run a new one of `row` goes by, and the run it takes over from: the
/// `unsettled` end it restarts, else its session's last, unless it starts
/// fresh because it takes over from a cheaper run.
pub(super) fn run_before(
    store: &Store,
    row: &Activation,
    unsettled: Option<&Activation>,
) -> Result<(Option<Activation>, Option<i64>), String> {
    let handed_from = store
        .hand_over(row.id)
        .map_err(|error| error.to_string())?
        .handed_from;
    let before = match unsettled {
        Some(earlier) => Some(earlier.clone()),
        // Its restart goes on from it, as any run's does.
        // One that follows a changed pick may resume it.
        None if row.retry_of.is_none()
            && wake_model::forced_from(store, row.id)
                .map_err(|error| error.to_string())?
                .is_some() =>
        {
            None
        }
        None => store
            .session_before(row)
            .map_err(|error| error.to_string())?,
    };
    Ok((before, handed_from))
}

/// The brief a run of `row` starts from, and the handoff that follows it:
/// what `handed`, a run its session starts fresh for its size, and
/// `handed_from`, a cheaper run it takes over from, leave it.
pub(super) fn start_brief(
    store: &Store,
    config: &Config,
    row: &Activation,
    charter_path: &Path,
    subject: Subject,
    (handed, handed_from): (Option<&Activation>, Option<i64>),
    read_at: i64,
) -> Result<(crate::brief::Brief, String), String> {
    let (mut handoff, mut carried) = match handed {
        Some(before) => activation_handoff(store, before)?,
        None => (String::new(), None),
    };
    // The fixed part between its two lines, as after every compaction.
    let mut owners = Owners::fresh(store, &row.role, subject).map_err(|error| error.to_string())?;
    if let Some(from) = handed_from {
        let (taken_over, taken, owner_posts) = handed_over(store, config, from)?;
        handoff = format!("{taken_over}\n\n{handoff}").trim_end().to_string();
        carried = carried.or(taken);
        owners
            .also(store, &row.role, &owner_posts)
            .map_err(|error| error.to_string())?;
    }
    let brief = activation_brief(
        store,
        config,
        row,
        charter_path,
        subject,
        carried,
        owners,
        read_at,
    )?;
    Ok((brief, handoff))
}

/// The prompt of a run started fresh: the brief, its handoff, that it is on a
/// cheaper model when `wake_key` says it is, then the owner's words that follow it.
pub(super) fn start_text(
    config: &Config,
    brief: &crate::brief::Brief,
    handoff: &str,
    wake_key: &str,
) -> Result<String, String> {
    let text = brief.framed();
    let text = match handoff.is_empty() {
        true => text,
        false => format!("{}\n\n{handoff}", text.trim_end()),
    };
    Ok(brief.owners.close(note_cheaper(config, text, wake_key)?))
}
