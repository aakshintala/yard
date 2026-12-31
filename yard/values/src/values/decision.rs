//! Passive decision records and their shared amendment interpretation.
//! Recording, ratification, release and send scheduling remain in storage or execution.

use super::authority::OWNER;
use super::ids::{TicketId, Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// An owner answer, recorded as the owner's.
    Owner,
    /// A team decision; it counts once a second role ratifies it.
    Team,
    /// A role's answer to the question pass, its ruling on findings held
    /// for it, or its note on an unpark. Settled when recorded. The owner's
    /// note on a console unpark is `Owner`.
    Role,
    /// An owner answer given in a role's session and recorded by that role
    /// (`docs/design/identities.md`, section 4a). It counts as an owner
    /// answer until the owner retracts it.
    OwnerSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    /// The ticket it is on; none for a decision whose subject is a topic
    /// that names no ticket.
    pub ticket: Option<TicketId>,
    /// The board topic it is on, for an owner answer recorded in session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<i64>,
    /// Counts from 1 per ticket, or per topic when there is no ticket.
    pub n: i64,
    pub kind: DecisionKind,
    /// The decision in one sentence.
    pub text: String,
    /// The doc or ADR that holds the reason.
    pub doc: Option<String>,
    /// The role that decided, when recorded.
    pub decided_by: Option<String>,
    /// The role that ratified a team decision.
    pub ratified_by: Option<String>,
    /// When it was ratified.
    pub ratified_at: Option<Timestamp>,
    /// When it was recorded.
    pub at: Timestamp,
    /// The role that recorded an owner answer given in its session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    /// When the owner said an answer recorded in session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said_at: Option<Timestamp>,
    /// When the owner retracted it; it no longer counts from then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retracted_at: Option<Timestamp>,
    /// The id an imported ruling had before yard (move.md section 3). A
    /// command that takes a decision's name takes this too.
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The comment an imported ruling or plan came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Decision {
    /// The id the roles and the note use: `D-<ticket>-<n>`, or
    /// `D-P<topic>-<n>` for one on a topic with no ticket.
    pub fn name(&self) -> String {
        match (self.ticket, self.topic) {
            (None, Some(topic)) => format!("D-P{topic}-{}", self.n),
            (ticket, _) => format!("D-{}-{}", ticket.map_or(0, |t| t.0), self.n),
        }
    }

    /// An owner answer, or a team decision that has been ratified, and not
    /// retracted.
    pub fn settled(&self) -> bool {
        self.retracted_at.is_none()
            && (self.kind != DecisionKind::Team || self.ratified_by.is_some())
    }
}

/// One line of a ticket's Amendments, with what a running job is sent of
/// it (`docs/design/harness.md` section 2): its id, who made it, and when it
/// came into force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Amendment {
    /// `D-<ticket>-<n>` or `P-<post>`.
    pub item: String,
    pub by: String,
    /// When it came into force: when recorded, or a team decision when
    /// ratified.
    pub in_force_at: Timestamp,
    /// The line, as the brief's Amendments carry it.
    pub line: String,
}

/// The Amendments line of a settled decision, and what a running job is sent
/// of it.
pub fn decision_amendment(decision: &Decision) -> Amendment {
    let doc = decision.doc.as_deref().map(|doc| format!(" ({doc})"));
    // An owner decision says so: a role must not read it as its own.
    let who = if decision.kind == DecisionKind::Owner {
        " (owner)"
    } else {
        ""
    };
    let by = match decision.kind {
        DecisionKind::Owner | DecisionKind::OwnerSession => OWNER.to_string(),
        _ => decision
            .decided_by
            .clone()
            .unwrap_or_else(|| "a role".to_string()),
    };
    let in_force_at = match decision.kind {
        DecisionKind::Team => decision.ratified_at.unwrap_or(decision.at),
        _ => decision.at,
    };
    Amendment {
        item: decision.name(),
        by,
        in_force_at,
        line: format!(
            "- {}{who}: {}{}",
            decision.name(),
            decision.text,
            doc.unwrap_or_default()
        ),
    }
}
