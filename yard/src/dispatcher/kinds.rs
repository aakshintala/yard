//! Placement by label (worker.md section 6, "A host for a label"): a repo's
//! `host_for_label` sends a ticket carrying a named label only to a host of
//! that kind, and one carrying none to the other kinds first. The kind is the
//! OS a host's worker reports (`capacity.os`); a host in this process is of
//! yardd's own.
//!
//! The one dispatcher file that reads a ticket's labels, and only for this
//! rule: the order tickets start in never reads them (milestones decide;
//! `store::milestones` tests hold every other dispatcher file to that).

use super::*;
use crate::config::{HostKind, own_os};

/// What `[repos.<name>] host_for_label` says of one ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KindRule {
    /// No rule: its repo names no label, or a host mark overrides it.
    Any,
    /// A label it carries names `kind`: it is placed only on a host of that
    /// kind, and waits for one.
    Needs { kind: HostKind, label: String },
    /// Its labels name two kinds: it holds until a role removes one.
    Both(Vec<HostKind>),
    /// It carries none of the labels: a host of a `named` kind takes it only
    /// when no other host that would has a lane free.
    Prefers { named: BTreeSet<HostKind> },
}

impl KindRule {
    /// Whether a host of `kind` may take the ticket at all.
    pub(crate) fn admits(&self, kind: Option<HostKind>) -> bool {
        match self {
            KindRule::Any | KindRule::Prefers { .. } => true,
            KindRule::Needs { kind: wanted, .. } => kind == Some(*wanted),
            KindRule::Both(_) => false,
        }
    }

    /// The words that hold a ticket already placed on a host of `kind` it
    /// may not run on, when the rule bars it. A host whose kind is not known
    /// (a worker not heard yet, or too old to report its OS) cannot be shown
    /// to be the wanted kind, so it bars a `Needs` ticket too: the rule has
    /// no fallback. The worktree is not moved from under it.
    pub(crate) fn bars_placed(&self, host: &str, kind: Option<HostKind>) -> Option<String> {
        match (self, kind) {
            (
                KindRule::Needs {
                    kind: wanted,
                    label,
                },
                Some(on),
            ) if on != *wanted => Some(format!(
                "placed on {host}, a {on} host, but labelled {label} for a {wanted} host; \
                 remove the label or mark it for {host}",
                host = crate::config::shown_host(host)
            )),
            (
                KindRule::Needs {
                    kind: wanted,
                    label,
                },
                None,
            ) => Some(format!(
                "placed on {host}, whose kind is not known, but labelled {label} for a \
                 {wanted} host; waits until it reports {wanted}, or mark it for {host}",
                host = crate::config::shown_host(host)
            )),
            (KindRule::Both(kinds), _) => Some(held_line(kinds)),
            _ => None,
        }
    }

    /// Whether a host of `kind` is one the ticket takes only when no other
    /// has a lane free.
    pub(crate) fn spares(&self, kind: Option<HostKind>) -> bool {
        match self {
            KindRule::Prefers { named } => kind.is_some_and(|kind| named.contains(&kind)),
            _ => false,
        }
    }

    /// The words the ticket's lane wait adds: "waits for a lane on a mac
    /// host (area:app)". `None` when the rule moved nothing.
    pub(crate) fn lane_note(&self) -> Option<String> {
        match self {
            KindRule::Needs { kind, label } => {
                Some(format!("waits for a lane on a {kind} host ({label})"))
            }
            _ => None,
        }
    }
}

/// The rule `ticket`'s repo's `host_for_label` gives it. A host mark
/// overrides it.
pub(crate) fn kind_rule(config: &Config, ticket: &Ticket) -> KindRule {
    let Some(rules) = config
        .repos
        .get(&ticket.repo)
        .map(|repo| &repo.host_for_label)
    else {
        return KindRule::Any;
    };
    if rules.is_empty() || ticket.host_mark.is_some() {
        return KindRule::Any;
    }
    // The table's own order: the first label that names each kind.
    let mut named: BTreeMap<HostKind, &str> = BTreeMap::new();
    for (label, kind) in rules {
        if ticket.labels.iter().any(|carried| carried == label) {
            named.entry(*kind).or_insert(label);
        }
    }
    let mut kinds = named.into_iter();
    match (kinds.next(), kinds.len()) {
        (None, _) => KindRule::Prefers {
            named: rules.values().copied().collect(),
        },
        (Some((kind, label)), 0) => KindRule::Needs {
            kind,
            label: label.to_string(),
        },
        (Some((kind, _)), _) => KindRule::Both(
            std::iter::once(kind)
                .chain(kinds.map(|(kind, _)| kind))
                .collect(),
        ),
    }
}

/// The kind of `host`: its worker's reported OS, or for a host in this
/// process yardd's own. `None` for a worker not heard yet, one too old to
/// say, or an OS that is neither kind.
pub(crate) fn host_kind(config: &Config, shared: &Shared, host: &str) -> Option<HostKind> {
    match config.remote(host) {
        false => HostKind::of(own_os()),
        true => shared
            .workers
            .get(host)
            .and_then(|connection| connection.capacity())
            .and_then(|capacity| capacity.os)
            .and_then(|os| HostKind::of(&os)),
    }
}

/// The line of a ticket [`KindRule::Both`] holds: "labels name both mac
/// and linux; remove one".
pub(super) fn held_line(kinds: &[HostKind]) -> String {
    let kinds: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
    format!("labels name both {}; remove one", kinds.join(" and "))
}

/// `waiting` with the rule's words added to a lane wait's detail, so a
/// ticket the rule keeps on one kind says why it is not on a free host of
/// another.
pub(super) fn with_lane_note(rule: &KindRule, mut waiting: Waiting) -> Waiting {
    let lane = matches!(waiting.reason, Reason::LaneCap | Reason::Outranked);
    if let (true, Some(note)) = (lane, rule.lane_note()) {
        waiting.detail = Some(match waiting.detail.take() {
            Some(detail) => format!("{detail}; {note}"),
            None => note,
        });
    }
    waiting
}
