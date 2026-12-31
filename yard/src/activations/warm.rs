//! Keeping each role's fixed part in the prompt cache (roles.md section 1;
//! t-2267): one small request for a role and model whose sessions have been
//! quiet for [`QUIET`], so the next session reads the fixed part instead of
//! storing it again. A request is no activation.
//!
//! Holds: when a warm-up is due, its job, and how one ends.
//!
//! Edit for: what a warm-up sends, or when one is sent.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::config::{Config, Model, Role};
use crate::ports::job_runner::{ActivationJob, JobHandle, JobRunner, JobState};
use crate::store::{OpenWarmup, Store, WarmupEnd};
use crate::types::{Tier, Timestamp};

/// How long a role's model goes unused before a warm-up: under the five
/// minutes the cache lives, with room for a tick.
const QUIET: Duration = Duration::from_secs(270);

/// The one message a warm-up sends.
pub(super) const MESSAGE: &str = "Reply with OK.\n";

/// How long a warm-up's job may run.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The settings hook that refuses every tool call, so a warm-up, which has
/// the role's tools so that its prefix is the session's, can run nothing.
const DENY: &str = "echo 'a cache warm-up runs nothing' >&2; exit 2";

/// Record what ended, then send what is due. Every failure is logged and
/// dropped: nothing here holds the activation host or raises an alert.
pub(super) fn pass(store: &Store, config: &Config, jobs: &dyn JobRunner) {
    if let Err(error) = collect(store, jobs).and_then(|()| send_due(store, config, jobs)) {
        eprintln!("yardd: cache warm-ups: {error}");
    }
}

fn collect(store: &Store, jobs: &dyn JobRunner) -> Result<(), String> {
    for open in store.open_warmups().map_err(|error| error.to_string())? {
        let end = match ended(store, jobs, &open) {
            Ok(None) => continue,
            Ok(Some(end)) => end,
            Err(error) => {
                eprintln!("yardd: cache warm-up {}: {error}", open.id);
                WarmupEnd {
                    failed: true,
                    ..WarmupEnd::default()
                }
            }
        };
        store
            .warmup_ended(open.id, end)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// How `open`'s job ended; `None` while it runs.
fn ended(
    store: &Store,
    jobs: &dyn JobRunner,
    open: &OpenWarmup,
) -> Result<Option<WarmupEnd>, String> {
    let handle = match &open.handle {
        Some(handle) => JobHandle(handle.clone()),
        // `yardd` stopped between recording it and recording its job.
        None => jobs
            .find(&open.key)
            .map_err(|error| error.to_string())?
            .ok_or("its job never started")?,
    };
    let Some(state) = store
        .heed_remover(jobs.wait_for(&handle, Duration::ZERO))
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let result = store
        .heed_remover(jobs.result(&handle))
        .map_err(|error| error.to_string())?;
    if state == JobState::Failed {
        eprintln!("yardd: cache warm-up {} failed: {}", open.id, result.log);
    }
    Ok(Some(WarmupEnd {
        failed: state == JobState::Failed,
        cost_usd: result.usage.cost_usd,
        cache_read: result.usage.cache_read_tokens,
        cache_write: result.usage.cache_write_tokens,
    }))
}

fn send_due(store: &Store, config: &Config, jobs: &dyn JobRunner) -> Result<(), String> {
    let failed = |error: crate::store::StoreError| error.to_string();
    if store.activations_held().map_err(failed)? {
        return Ok(());
    }
    let now = store.now();
    let ago = |span: Duration| {
        let millis = i64::try_from(span.as_millis()).unwrap_or(i64::MAX);
        Timestamp(now.0.saturating_sub(millis))
    };
    let quiet = ago(QUIET);
    for (name, role) in config.activating_roles() {
        let Some(minutes) = role.keep_cache_warm_minutes else {
            continue;
        };
        // A session on another machine reads that machine's account's cache,
        // which a warm-up from here would not keep.
        if config.remote_roles.is_on()
            && store.role_default_host(name).map_err(failed)? != config.service.host
        {
            continue;
        }
        let members: Vec<&str> = config
            .shared_charters
            .values()
            .find(|group| group.members.iter().any(|member| member == name))
            .map(|group| group.members.iter().map(String::as_str).collect())
            .unwrap_or_else(|| vec![name]);
        let since = ago(Duration::from_secs(minutes.saturating_mul(60)));
        // Each enabled member's window covers sessions of the whole group.
        let mut models: BTreeMap<String, (bool, Timestamp)> = BTreeMap::new();
        for member in &members {
            for session in store.recent_role_sessions(member, since).map_err(failed)? {
                let used = session.used_at;
                let seen = models.entry(session.model).or_insert((false, used));
                seen.0 |= session.prompt_cache.as_deref() == Some("5m");
                seen.1 = seen.1.max(used);
            }
        }
        for (model, (five_minutes, used)) in models {
            if !five_minutes || used > quiet {
                continue;
            }
            let mut warmed = false;
            for member in &members {
                warmed |= store.warmed_since(member, &model, quiet).map_err(failed)?;
            }
            if warmed {
                continue;
            }
            // A model the role no longer lists has no next session.
            let Some(entry) = entry_of(role, &model) else {
                continue;
            };
            // Read for each request: the role limit is the launch's own.
            let quota = store.quota_view(&config.quota).map_err(failed)?.launching();
            if quota
                .bar(&entry.provider(), entry.quota_key.as_deref())
                .is_some()
            {
                continue;
            }
            if let Err(error) = send(store, config, jobs, name, role, &model) {
                eprintln!("yardd: cache warm-up for {name} on {model}: {error}");
            }
        }
    }
    Ok(())
}

fn entry_of<'a>(role: &'a Role, model: &str) -> Option<&'a Model> {
    // `model_steps` holds no owner-thread entry (roles.md section 10).
    let threads = role.owner_threads.iter().flat_map(|own| own.entries());
    role.model_steps()
        .into_iter()
        .map(|(_, step)| step)
        .chain(threads.map(|(_, step)| step))
        .flat_map(|step| [Tier::Small, Tier::Normal, Tier::Deep].map(|tier| step.get(tier)))
        .flatten()
        .find(|entry| entry.recorded() == model)
}

fn send(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    name: &str,
    role: &Role,
    model: &str,
) -> Result<(), String> {
    let charter_path = role.charter.as_ref().ok_or("the role names no charter")?;
    let charter = std::fs::read_to_string(charter_path)
        .map_err(|error| format!("{}: {error}", charter_path.display()))?;
    let authority = config.authority.read()?;
    let owned = crate::brief::role_names(store, config).map_err(|error| error.to_string())?;
    let names: Vec<(&str, &str)> = owned
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let preamble = crate::briefs::activation_preamble(
        &config.jobs.briefs,
        &names,
        crate::skills::names(config).as_deref(),
    )?;
    let fixed = if let Some((shared, _)) = config.shared_charter_parts(name, &charter)? {
        crate::brief::framed_shared_fixed(
            store, name, role, &preamble, &authority, &charter, &shared,
        )
    } else {
        crate::brief::framed_fixed(store, name, role, &preamble, &authority, &charter)
    }
    .map_err(|error| error.to_string())?;
    let worktree = super::activation_dir(charter_path, name, &config.jobs.state);
    std::fs::create_dir_all(&worktree)
        .map_err(|error| format!("{}: {error}", worktree.display()))?;
    super::hook_settings(&worktree, role.compaction_hooks)?;
    let settings = deny_every_tool(&crate::config::auto_mode::settings(&config.authority)?)?;
    let (id, key) = store
        .new_warmup(name, model)
        .map_err(|error| error.to_string())?;
    let spec = super::activation_spec(
        worktree,
        format!("{fixed}{MESSAGE}"),
        ActivationJob {
            warm_up: true,
            outputs: None,
            id,
            model: model.to_string(),
            timeout_ms: TIMEOUT.as_secs() * 1000,
            token: String::new(),
            compact_window_tokens: role.compact_window_tokens,
            command_output_max_chars: role.command_output_max_chars,
            prompt_cache: Some("5m".to_string()),
            role_tools: role.tools.clone(),
            auto_mode_settings: Some(settings),
            owner_messages: Vec::new(),
        },
    );
    let started = jobs.ready(&key).and_then(|()| jobs.start(&key, &spec));
    match store.heed_remover(started) {
        Ok(handle) => store
            .warmup_started(id, &handle.0)
            .map_err(|error| error.to_string()),
        Err(error) => {
            // Dropped, not tried again before the next quiet spell. A job
            // that did launch is left to its own time limit.
            let end = WarmupEnd {
                failed: true,
                ..WarmupEnd::default()
            };
            store
                .warmup_ended(id, end)
                .map_err(|error| error.to_string())?;
            Err(error.to_string())
        }
    }
}

/// `settings` with a `PreToolUse` hook that refuses every call. A hook is no
/// part of the request, so the cached prefix stays the session's.
pub(crate) fn deny_every_tool(settings: &str) -> Result<String, String> {
    let mut value: serde_json::Value =
        serde_json::from_str(settings).map_err(|error| error.to_string())?;
    let object = value.as_object_mut().ok_or("the settings are no object")?;
    object.insert(
        "hooks".to_string(),
        serde_json::json!({"PreToolUse": [
            {"matcher": "*", "hooks": [{"type": "command", "command": DENY}]}
        ]}),
    );
    Ok(value.to_string())
}
