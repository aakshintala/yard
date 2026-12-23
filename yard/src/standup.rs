//! The stand-up's brief and token (`docs/design/roles.md`, section 4;
//! ticket R20). A `standup` activation's subject is the stand-up's topic;
//! its brief is the activation brief with `briefs/standup.md` and the
//! stand-up's ask in place of the ask. Its token, under identities
//! enforcement, permits a reply in the topic and reads; the chair's also
//! the ledger commands, the summary and the resolve.
//!
//! Holds: The stand-up opened from the runs of one tick; the stand-up's brief
//! part and what its token may run.
//!
//! Edit it for: How a stand-up opens and what its token may run
//! (`docs/design/roles.md`, section 4).

use crate::brief::{Brief, Part, whole};
use crate::cli::{
    ActivationCommand, Command, ExportArgs, JournalCommand, LedgerCommand, LessonCommand, PostArgs,
    ResolveArgs, TicketCommand,
};
use crate::store::{OWNER, PostKind, Store, standup_name};

/// The stand-up's text, in the briefs dir.
pub const BRIEF_FILE: &str = "standup.md";
/// The budget of the part it fills, which replaces the ask's 1,000 bytes:
/// the brief's parts still sum within `brief_max_bytes`.
pub const PART_MAX_BYTES: usize = 3000;

/// The ask of the stand-up's chair, in the briefs dir; `{{standup}}` is the
/// stand-up's name and `{{topic}}` its topic's id.
pub const CHAIR_FILE: &str = "standup-chair.md";
/// The ask of every other role at the stand-up, with the same placeholders.
pub const READ_FILE: &str = "standup-read.md";

/// The ask file of a role that chairs the stand-up, or of one that does not.
pub fn ask_file(chair: bool) -> &'static str {
    match chair {
        true => CHAIR_FILE,
        false => READ_FILE,
    }
}

/// The part that ends a `standup` activation's brief: `briefs/standup.md`
/// (`text`), then what this activation is for: `ask`, the text of
/// [`ask_file`], filled for stand-up `standup` in topic `root`.
pub fn part(text: &str, ask: &str, standup: i64, root: i64) -> Result<Part, String> {
    let ask = crate::briefs::fill(
        ask.trim_end(),
        &[
            ("standup", &standup_name(standup)),
            ("topic", &format!("P-{root}")),
        ],
    );
    let body = format!("{}\n\n{ask}\n", text.trim_end());
    let part = whole("The stand-up", &body, PART_MAX_BYTES);
    if part.text.len() > PART_MAX_BYTES {
        return Err(format!(
            "briefs/{BRIEF_FILE} is {} bytes with its heading and ask, more than {PART_MAX_BYTES}",
            part.text.len()
        ));
    }
    Ok(part)
}

/// Put the stand-up's part in place of `brief`'s ask, its last part.
pub fn into_brief(brief: &mut Brief, part: Part) {
    match brief.parts.last_mut() {
        Some(last) => *last = part,
        None => brief.parts.push(part),
    }
}

/// The one message a stand-up turn sends into the conversation of the
/// role's `improve` run `run`, which it goes on from (section 4): the
/// topic's posts, `brief`'s subject part, then the stand-up's text and ask,
/// its last part. The run read the role's inputs already: none is sent
/// again.
pub fn adopt_prompt(run: i64, brief: &Brief) -> String {
    let subject = brief
        .parts
        .iter()
        .find(|part| part.name == "Subject")
        .map_or("", |part| part.text.as_str());
    // Posts the run never listed: it carried no such list (D-1464-1).
    let unstarted = brief
        .parts
        .iter()
        .find(|part| part.name == crate::brief::UNSTARTED_PART)
        .map_or("", |part| part.text.as_str());
    let standup = brief.parts.last().map_or("", |part| part.text.as_str());
    format!(
        "Your improve run A-{run} has ended and the stand-up has opened. This session goes on \
         as your turn at it: what you read for the run is not sent again.\n\n{subject}{unstarted}{standup}"
    )
}

/// Why `role`'s `standup` activation in stand-up `standup` may not run
/// `command`, if it may not (section 4): reads, and a reply in the
/// stand-up's topic; for the chair also `yard ledger`, the summary (a
/// report to `owner`) and the close of the topic.
pub fn refusal(store: &Store, role: &str, standup: i64, command: &Command) -> Option<String> {
    let topic = store.standup_topic(standup).ok().flatten();
    let in_topic = |id: i64| {
        topic.is_some()
            && store
                .topic(id)
                .is_ok_and(|found| Some(found.root.id) == topic)
    };
    let chair = role == store.standup_chair();
    let reads = matches!(
        command,
        Command::Events(_)
            | Command::Read(_)
            // A thread as Markdown is a read, as `read --topic` is.
            | Command::Export(ExportArgs { topic: Some(_), .. })
            | Command::Status(_)
            | Command::Wait(_)
            | Command::Search(crate::cli::SearchArgs { .. })
            | Command::Query(_)
            | Command::Improve { .. }
            | Command::Ticket {
                command: TicketCommand::Show(_)
                    | TicketCommand::Template(_)
                    | TicketCommand::List(_),
            }
            | Command::Lesson {
                command: LessonCommand::List { .. },
            }
            | Command::Journal {
                command: JournalCommand::List { .. } | JournalCommand::Show { .. },
            }
            | Command::Activation {
                command: ActivationCommand::List { .. }
                    | ActivationCommand::Show { .. }
                    | ActivationCommand::Brief { .. }
                    | ActivationCommand::Cost { .. }
                    // The hooks yardd writes run these at a compaction of
                    // the activation's own session (section 10).
                    | ActivationCommand::CompactNote
                    | ActivationCommand::Restore
                    | ActivationCommand::Restored { .. },
            }
            | Command::Ledger {
                command: LedgerCommand::List { .. },
            }
    );
    if reads {
        return None;
    }
    let allowed = match command {
        Command::Post(PostArgs {
            kind: PostKind::Post,
            reply_to: Some(id),
            reach: None,
            ..
        }) => in_topic(*id),
        Command::Post(PostArgs {
            kind: PostKind::Post,
            to,
            reply_to: None,
            reach: None,
            tags,
            fyi,
            ..
        }) => chair && to.len() == 1 && to[0] == OWNER && tags.is_empty() && fyi.is_empty(),
        Command::Resolve(ResolveArgs { id, .. }) => chair && in_topic(*id),
        Command::Ledger { .. } => chair,
        _ => false,
    };
    (!allowed).then(|| {
        let more = match chair {
            true => ", and as its chair the ledger commands, the summary to owner and the close",
            false => "",
        };
        format!(
            "a stand-up activation may read and reply in its topic{more}, nothing else \
             (roles.md section 4)"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .join(BRIEF_FILE);
        std::fs::read_to_string(path).unwrap()
    }

    fn ask(chair: bool) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .join(ask_file(chair));
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_brief_says_ending_with_no_write_is_the_usual_end_and_fits_its_part() {
        let text = text();
        // Section 4, step 3, in its words.
        assert!(
            text.contains("Ending with no write is the usual end and is not `unsettled`"),
            "{text}"
        );
        for needed in [
            "OBJECTION LC-<n>",
            "WITHDRAWN LC-<n>",
            "yard ledger measure",
            "600 bytes",
        ] {
            assert!(text.contains(needed), "{needed}");
        }
        for chair in [true, false] {
            let part = part(&text, &ask(chair), 1, 2).unwrap();
            assert!(part.text.len() <= PART_MAX_BYTES, "{}", part.text.len());
            assert!(part.text.contains("(topic P-2)"), "{}", part.text);
            assert!(!part.text.contains("{{"), "{}", part.text);
        }
    }
}
