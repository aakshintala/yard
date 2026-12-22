//! Navigation's metadata-only fold. Badge reads hold one small row at a
//! time, and counters per channel and configured role, not board history.

use std::cmp::Reverse;

use serde_json::{Value, json};

use crate::store::{OWNER, PostKind, Store, StoreError};

#[derive(Default)]
struct Counts {
    open: usize,
    owed: usize,
    unread: usize,
    waiting: bool,
    last_at: Option<i64>,
    activity: Option<(u8, i64)>,
}

impl Counts {
    fn add(&mut self, open: bool, owed: bool, unread: bool, waiting: bool, at: i64) {
        self.last_at = Some(self.last_at.map_or(at, |held| held.max(at)));
        if open {
            self.open += 1;
            self.owed += usize::from(owed);
            self.unread += usize::from(unread);
            self.waiting = (self.open == 1 || self.waiting) && waiting;
        }
    }
}

/// `GET /api/nav`: queries only metadata and folds it as SQLite yields it.
pub fn nav(store: &Store, roles: &[&str], paused: bool) -> Result<Value, StoreError> {
    let works = store.works()?;
    let mut channels: Vec<Counts> = works.iter().map(|_| Counts::default()).collect();
    let mut direct: Vec<Counts> = roles.iter().map(|_| Counts::default()).collect();
    let mut general = Counts::default();
    let pending_answers = store.pending_answers()?.len();
    let mut needs_you = super::owner_parks(store)?.len() + pending_answers;
    let mut alert = false;
    store.visit_topic_nav(|topic| {
        needs_you += usize::from(topic.owed);
        alert |= topic.open && topic.kind == PostKind::Alert && topic.sender == "yardd";
        let mine = topic.subscribers.iter().any(|name| name == OWNER);
        let direct_role = match &topic.standing {
            Some(role) => roles.iter().position(|candidate| *candidate == role),
            None => (topic.work.is_none()
                && mine
                && topic.subscribers.len() == 2
                && !(topic.triage && topic.tagged))
                .then(|| {
                    roles
                        .iter()
                        .position(|role| topic.subscribers.iter().any(|name| name == role))
                })
                .flatten(),
        };
        if let Some(index) = direct_role {
            let counts = &mut direct[index];
            counts.add(
                topic.open,
                topic.owed,
                topic.unread,
                topic.waiting,
                topic.last_at,
            );
            if topic.open {
                let mut entry = store.nav_activity(topic.root, roles[index])?;
                // Old park notices could open Direct threads. Their running
                // jobs have park subjects, not topic or post subjects. Only
                // running activations and this ticket's events are read here.
                if topic.kind == PostKind::Park {
                    for job in store.running_activations()? {
                        if job.role != roles[index] {
                            continue;
                        }
                        if let Some(("park", seq)) = job.subject.split_once(':')
                            && let Ok(seq) = seq.parse()
                            && super::park_root(store, seq)? == Some(topic.root)
                        {
                            let since = job.started_at.unwrap_or(job.queued_at).0;
                            if entry.is_none_or(|held| held.0 != 0 || since < held.1) {
                                entry = Some((0, since));
                            }
                        }
                    }
                }
                if let Some(entry) = entry
                    && counts
                        .activity
                        .is_none_or(|held| (entry.0, Reverse(entry.1)) < (held.0, Reverse(held.1)))
                {
                    counts.activity = Some(entry);
                }
            }
        }
        let ended_notice = topic.only_yardd
            && !topic.open_alert
            && !topic.owed
            && !(topic.open && matches!(topic.kind, PostKind::Question | PostKind::Park));
        if mine
            && topic.work.is_none()
            && topic.standing.is_none()
            && direct_role.is_none()
            && !ended_notice
        {
            general.add(
                topic.open,
                topic.owed,
                topic.unread,
                topic.waiting,
                topic.last_at,
            );
        }
        if let Some(index) = works.iter().position(|work| Some(work.id) == topic.work) {
            channels[index].add(
                topic.open,
                topic.owed,
                topic.unread,
                topic.waiting,
                topic.last_at,
            );
        }
        Ok(())
    })?;
    let marks = store.marks(roles)?;
    let pictures = store.picture_hashes()?;
    let role_marks: serde_json::Map<String, Value> = marks
        .iter()
        .map(|(role, mark)| {
            (
                role.clone(),
                json!({"mark": mark.mark, "picture": pictures.get(role)}),
            )
        })
        .collect();
    let works: Vec<Value> = works
        .iter()
        .zip(channels)
        .map(|(work, counts)| -> Result<Value, StoreError> {
            let last_at = store.work_last(work.id)?;
            Ok(json!({
                "slug": work.slug, "name": work.name,
                "kind": if work.keeper.is_some() { "stream" } else { "work" },
                "scope": work.scope, "keeper": work.keeper,
                "open": counts.open, "needs_you": counts.owed, "waiting": counts.waiting,
                "unread": if work.hidden { 0 } else { counts.unread }, "hidden": work.hidden,
                "last_at": last_at,
            }))
        })
        .collect::<Result<_, _>>()?;
    let direct: Vec<Value> = roles.iter().zip(direct).map(|(role, counts)| -> Result<Value, StoreError> { Ok(json!({
        "role": role, "needs_you": counts.owed, "last_at": store.direct_last(role)?,
        "reading": false, "unread": counts.unread, "mark": marks[*role].mark,
        "activity": counts.activity.map(|(state, _)| if state == 0 { "working" } else { "has_it" }),
    })) }).collect::<Result<_, _>>()?;
    let general_last = store.general_last(roles)?;
    let state = if alert || !store.open_conditions()?.is_empty() {
        "trouble"
    } else if paused {
        "paused"
    } else {
        "running"
    };
    Ok(json!({
        "needs_you": needs_you, "pending_answers": pending_answers,
        "merged_today": store.merged_count_since(super::super::tickets::start_of_day(store))?,
        "open_tickets": store.open_ticket_count()?, "works": works,
        "general": {"open": general.open, "needs_you": general.owed, "unread": general.unread, "last_at": general_last},
        "direct": direct, "roles": role_marks, "owner": {"picture": pictures.get(OWNER)},
        "system": {"state": state},
    }))
}
