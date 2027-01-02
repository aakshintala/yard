//! A `status` activation's brief and what its token may run
//! (`docs/design/roles.md`, section 3, "The status note"; t-1181):
//! `briefs/status.md` filled for the repo, the authority file, the charter,
//! then the facts pack `yardd` assembled as the starting point for the run's
//! read-only investigation.
//!
//! Edit it for: the brief's parts and budgets, and the commands a status
//! activation may run. What the pack holds is `store/status_notes.rs`'s.

use crate::brief::{Brief, Part, whole};
use crate::cli::{ActivationCommand, Command, JobCommand, PostArgs, TicketCommand};
use crate::config::Role;
use crate::store::{OWNER, PostKind, StatusNote, Store, status_slug};

/// The run's preamble, in the briefs dir, and its budget.
pub(crate) const PREAMBLE_FILE: &str = "status.md";
pub(crate) const PREAMBLE_MAX_BYTES: usize = 6000;

pub(crate) use crate::values::constants::PACK_MAX_BYTES;

/// `briefs/status.md` from `[jobs] briefs`, filled for `note`.
pub(crate) fn preamble(shared: &std::path::Path, note: &StatusNote) -> Result<String, String> {
    crate::briefs::Briefs::from(shared.to_path_buf()).fill(
        PREAMBLE_FILE,
        &[
            ("role", &note.role),
            ("repo", &note.repo),
            ("slug", &status_slug(&note.repo)),
        ],
    )
}

/// The `status` brief of note `id`: the preamble with the role names part
/// after it, the authority file, the role's charter, then the facts pack.
/// Reads only.
pub(crate) fn build(
    store: &Store,
    shared: &std::path::Path,
    role: &Role,
    id: i64,
    names: &[(&str, &str)],
    authority: &str,
    charter: &str,
) -> Result<Brief, String> {
    let note = store.status_note(id).map_err(|error| error.to_string())?;
    let preamble = crate::briefs::with_role_names(shared, names, &preamble(shared, &note)?)?;
    let fixed = [
        (
            "How a status note works",
            preamble.as_str(),
            PREAMBLE_MAX_BYTES,
            "briefs/status.md",
        ),
        (
            crate::config::authority::AUTHORITY_TITLE,
            authority,
            role.authority_max_bytes,
            "the authority file",
        ),
        ("Charter", charter, role.charter_max_bytes, "the charter"),
    ];
    let mut parts: Vec<Part> = Vec::with_capacity(fixed.len() + 1);
    for (title, text, budget, file) in fixed {
        let part = whole(title, text, budget);
        if part.text.len() > budget {
            return Err(format!(
                "{file} is {} bytes with its heading, more than {budget}",
                part.text.len()
            ));
        }
        parts.push(part);
    }
    let stable_bytes = parts.iter().map(|part| part.text.len()).sum();
    let pack = store
        .status_facts(&note)
        .map_err(|error| error.to_string())?;
    // Not held: the pack fits itself, and passes the budget rather than
    // cut what the owner is owed.
    parts.push(whole("The facts pack", &pack, PACK_MAX_BYTES));
    Ok(Brief {
        skills_given: Default::default(),
        parts,
        stable_bytes,
        cache_bytes: None,
        lessons_applied: Vec::new(),
        lessons_left_out: Vec::new(),
        lessons_always: Vec::new(),
        always_lines: Vec::new(),
        always_footer: String::new(),
        always_cut: Vec::new(),
        posts: Vec::new(),
        shown_event: None,
        owners: Default::default(),
    })
}

/// Why a `status` activation on note `id` may not run `command`, if it may
/// not: it reads, posts its note as a topic root to `owner` in the repo's
/// status channel, and runs the hooks of its own session, and nothing else.
pub(crate) fn refusal(store: &Store, id: i64, command: &Command) -> Option<String> {
    match command {
        Command::Events(_)
        | Command::Read(_)
        | Command::Query(_)
        | Command::Ticket {
            command: TicketCommand::Show(_),
        }
        | Command::Job {
            command: JobCommand::Log { .. },
        }
        | Command::Stats { .. }
        | Command::Activation {
            command:
                ActivationCommand::Show { .. }
                | ActivationCommand::Brief { .. }
                | ActivationCommand::HandUp { .. }
                | ActivationCommand::CompactNote
                | ActivationCommand::Restore
                | ActivationCommand::Restored { .. },
        } => None,
        Command::Post(post)
            if matches!(&**post, PostArgs {
            to,
            ask,
            kind: PostKind::Post,
            reply_to: None,
            reach: None,
            ticket: None,
            work: Some(work),
            tags,
            fyi,
            ..
        } if to.len() == 1
            && to[0] == OWNER
            && tags.iter().all(|tag| tag == OWNER)
            && ask.is_empty()
            && fyi.is_empty()
            && store
                .status_note(id)
                .is_ok_and(|note| *work == status_slug(&note.repo))) =>
        {
            None
        }
        _ => Some(
            "a status activation only reads and posts its note as a topic root to owner \
             in its repo's status channel (roles.md section 3)"
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests;
