//! Pure store-record text shared with briefs and reports; no assembly or queries.
use super::{Commitment, RepoDecision, RepoDecisionState};
use crate::values::text::{plain, when, word};
/// The met-commitment line carried by a brief and read back from its recorded text.
pub(crate) fn met_line(commitment: &Commitment) -> String {
    let text = plain(&commitment.text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "- {} (met, closed by yardd) {}: {text}\n",
        commitment.name(),
        commitment.closed_text.as_deref().unwrap_or_default(),
    )
}
pub(crate) fn awaiting(text: &str, role: &str) -> String {
    format!(
        "- awaiting {role}: {}",
        text.strip_prefix("- ").unwrap_or(text)
    )
}
/// A repo decision line, including its ratification state and document reach.
pub(crate) fn repo_entry(decision: &RepoDecision) -> String {
    let post = &decision.post;
    let reach = post.decision.as_ref();
    let doc = reach.and_then(|reach| reach.doc.as_deref()).unwrap_or("-");
    let doc_ticket = reach
        .and_then(|reach| reach.doc_ticket)
        .map_or("-".to_string(), |ticket| ticket.to_string());
    let state = word(&decision.state).unwrap_or_default();
    if decision.state == RepoDecisionState::Awaiting {
        let line = format!(
            "- P-{} by {}, {} ({doc}, {doc_ticket}): {}",
            post.id,
            post.sender,
            when(post.at),
            post.body.trim()
        );
        return awaiting(&line, &post.addressee);
    }
    format!(
        "- P-{} by {}, {} ({state}; {doc}, {doc_ticket}): {}",
        post.id,
        post.sender,
        when(post.at),
        post.body.trim()
    )
}
