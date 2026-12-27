//! Prompts for stopped, unsettled and resumed activations.

use super::*;

/// The one line the restart of a `timeout` or `failed` activation resumes
/// its session with (roles.md section 3, How an activation ends): why the
/// last run stopped and what settles `subject`, `ticket` being the
/// activation's.
pub fn stopped_prompt(subject: Subject, ticket: Option<TicketId>, reason: &str) -> String {
    let id = subject.id.unwrap_or_default();
    let settles = match subject.kind {
        SubjectKind::Park => {
            let ticket = ticket.map_or_else(|| "the ticket".to_string(), |t| t.to_string());
            format!("{ticket}'s park was unparked or answered")
        }
        SubjectKind::Post => format!("P-{id} was answered"),
        SubjectKind::Topic => format!("the thread P-{id} was settled"),
        SubjectKind::Due if subject.wake == Some(Wake::Sweep) => {
            "each listed stopped ticket, reminder and alert was handled".to_string()
        }
        SubjectKind::Due if subject.wake.is_some() => {
            format!("what woke you ({subject}) was handled")
        }
        SubjectKind::Due => format!("C-{id} was done or dropped"),
        SubjectKind::Alerts => "each listed alert was answered or cleared".to_string(),
        SubjectKind::Improve => "your improve report was written".to_string(),
        SubjectKind::Status => "your status note was posted or found empty".to_string(),
        SubjectKind::StatusPrep => "each listed park and repeat was handled".to_string(),
    };
    format!("Your last session stopped ({reason}) before {settles}; carry on.")
}

/// The session a resumed activation goes on from (roles.md section 10,
/// "Boundaries").
pub struct Resuming {
    /// The session's last activation.
    pub id: i64,
    pub end_reason: String,
    pub ended_at: Timestamp,
    /// The session.
    pub session: i64,
    /// The write sequence number the session's last prompt read the store
    /// at: everything after it is new to the session.
    pub shown_seq: i64,
    /// The write sequence number this prompt reads the store at, which the
    /// session's `shown_seq` becomes.
    pub read_at: i64,
    /// The newest ticket event when the session's last prompt was built:
    /// events after it are new to the session. None for a session whose
    /// last prompt predates the cursor: it gets the whole subject part.
    pub shown_event: Option<i64>,
    /// The newest ticket action when the session's last prompt was built:
    /// actions after it are new to the session.
    pub shown_action: i64,
    /// The stable part the session last saw, if recorded: a
    /// [`Brief::fixed_record`], or a bare stable hash.
    pub fixed_hash: Option<String>,
}

/// The whole prompt an `unsettled` activation's session is resumed with
/// once (roles.md section 3): one line naming its subject, `ticket` being
/// the activation's, and what would settle it.
pub fn unsettled_prompt(subject: Subject, ticket: Option<TicketId>) -> String {
    let id = subject.id.unwrap_or_default();
    match subject.kind {
        SubjectKind::Park => {
            let ticket = ticket.map_or_else(|| "The ticket".to_string(), |t| t.to_string());
            format!("{ticket}'s park is still open: unpark it, answer it, or post why you can't.")
        }
        SubjectKind::Post => {
            format!("P-{id} is not answered yet: reply to it, or post why you can't.")
        }
        SubjectKind::Topic => {
            format!("P-{id} is still open and not handled yet: act on it, or post why you can't.")
        }
        SubjectKind::Due if subject.wake.is_some() => format!(
            "What woke you ({subject}) is not handled yet: act on it, or post why you can't."
        ),
        SubjectKind::Due => format!(
            "C-{id} is still open: do it and run `yard commitment done C-{id}`, drop it, or post \
             why you can't."
        ),
        SubjectKind::Alerts => {
            "Reply separately to every remaining alert with --reply-to <post id>.".to_string()
        }
        SubjectKind::Improve => "Your improve report is not written yet: write it with the \
                                 command your brief names, or post why you can't."
            .to_string(),
        SubjectKind::Status => "Your status note is not posted yet: post it to the template, \
                                or end with no post when nothing needs the owner."
            .to_string(),
        SubjectKind::StatusPrep => {
            "Handle every listed park and repeat still open, or say why it is left.".to_string()
        }
    }
}

/// The boundary prompt a resumed session gets in place of `brief` (roles.md
/// section 10, "Boundaries"). It opens with how long ago the session last
/// ran and the line to read again what it read before. Then: the pieces of
/// the fixed part that changed since the session last saw it, each marked
/// as replacing the earlier one ([`Brief::fixed_changes`]); what is new on its subject (a topic's posts since
/// `shown_seq`, each one addressed to the role, tagging it or replying to
/// one of its posts whole and every other one a line; for a park, only
/// what the session was not shown: the park's report when the park is new,
/// the ticket's events after `shown_event` and the park topic's posts after
/// `shown_seq`, nothing already sent being sent again; else the subject
/// part, the fired commitment); what changed since `shown_seq`:
/// corrections to the session's own decisions, never cut; headlines of
/// what the role's other sessions wrote; the decisions part 7 would carry
/// that were recorded since, whole; the matched lessons added, replaced or
/// retired since; then the factory now and the ask. Only this prompt is
/// budgeted, part by part as the brief is; the session's own context is
/// not.
pub fn resume_prompt(
    store: &Store,
    name: &str,
    role: &Role,
    brief: &Brief,
    subject: Subject,
    last: &Resuming,
) -> Result<String, BriefError> {
    Ok(resume_prompt_shown(store, name, role, brief, subject, last)?.0)
}

/// [`resume_prompt`], the newest ticket event its subject lists, if it
/// lists any (what the session has now been shown of the ticket's events),
/// and the owner's posts it leaves to messages of their own: every one on
/// the subject the session was not given before.
pub fn resume_prompt_shown(
    store: &Store,
    name: &str,
    role: &Role,
    brief: &Brief,
    subject: Subject,
    last: &Resuming,
) -> Result<(String, Option<i64>, Owners), BriefError> {
    let part = |name: &str| {
        brief
            .parts
            .iter()
            .find(|part| part.name == name)
            .map_or("", |part| part.text.as_str())
    };
    let now = store.now();
    let ago = now.0.saturating_sub(last.ended_at.0) / 60_000;
    let mut text = format!(
        "This session last ran {}h {}m ago: A-{} ended {} at {}. Read a file or document again \
         before you rely on what you read earlier.\n\n",
        ago / 60,
        ago % 60,
        last.id,
        last.end_reason,
        when(last.ended_at)
    );
    if let Some(held) = last.fixed_hash.as_deref() {
        text += &brief.fixed_changes(held);
    }
    // A post delivered to the session while it ran is not repeated
    // (`docs/design/harness.md` section 2): in no subject, and not by the
    // subject part standing in for what is new.
    let delivered = store.delivered_to_activation(last.id)?;
    let written = store.written_after(last.shown_seq)?;
    let is_delivered = |id: i64| delivered.contains(&format!("P-{id}"));
    let written_posts: std::collections::BTreeSet<i64> = written
        .iter()
        .filter(|(kind, _, _)| kind == "post")
        .map(|(_, id, _)| *id)
        .collect();
    let new_posts: std::collections::BTreeSet<i64> = written_posts
        .iter()
        .copied()
        .filter(|id| !is_delivered(*id))
        .collect();
    let all_delivered = new_posts.is_empty() && !written_posts.is_empty();
    let delivered_posts: std::collections::BTreeSet<i64> =
        written_posts.difference(&new_posts).copied().collect();
    let owners = Owners::resumed(
        store,
        name,
        subject,
        last.session,
        &beside_post(store, subject, &new_posts, &delivered_posts)?,
    )?;
    // A park's subject is append-only on a resume (roles.md section 10,
    // Boundaries): what the session was shown is not sent again.
    let on_park = match (subject.kind, subject.id, last.shown_event) {
        (SubjectKind::Park, Some(seq), Some(after)) => {
            // The report is sent unless an earlier activation of this
            // session was on this park, whatever the event cursor says.
            let seen = store.session_had_subject(last.session, subject)?;
            Some(new_on_park(store, role, seq, after, seen)?)
        }
        _ => None,
    };
    let mut shown_event = None;
    match on_park {
        Some((park, shown)) => {
            shown_event = shown;
            text += &park;
            let posts = new_on_topic(
                store,
                name,
                role,
                subject,
                &new_posts,
                &delivered_posts,
                true,
                &owners,
            )?;
            text += &posts.unwrap_or_default();
        }
        None => match new_on_topic(
            store,
            name,
            role,
            subject,
            &new_posts,
            &delivered_posts,
            false,
            &owners,
        )? {
            Some(posts) => text += &posts,
            None if all_delivered => {}
            // A post the session was already given is not given again.
            None if subject.kind == SubjectKind::Post
                && store.session_had_subject(last.session, subject)? => {}
            // The earlier activations' final text is in the session.
            None if matches!(
                subject.kind,
                SubjectKind::Post | SubjectKind::Topic | SubjectKind::Due
            ) =>
            {
                let about = about(store, subject)?;
                text +=
                    &hold(subject_part(store, name, role, subject, &about, None, &owners)?.0).text;
            }
            // The whole subject part lists the ticket's newest events. It
            // is built again: the brief's names other owner posts as below.
            None if subject.kind == SubjectKind::Park => {
                let about = about(store, subject)?;
                let earlier = Some(None);
                let (park, shown) =
                    subject_part(store, name, role, subject, &about, earlier, &owners)?;
                text += &hold(park).text;
                shown_event = shown;
            }
            None => text += part("Subject"),
        },
    }
    let about = about(store, subject)?;
    // Corrections first, never cut: the session holds its own earlier
    // conclusion word for word.
    let edited = store.edited_session_posts(last.session)?;
    if !edited.is_empty() {
        text += &heading("Edited posts");
        for post in &edited {
            text += &format!(
                "{}\n{}\n\n",
                post_head(post, post.revision, " (edited)"),
                plain(post.brief_body().trim_end())
            );
        }
    }
    let corrections = store.corrections(last.session, last.shown_seq)?;
    let corrected: std::collections::BTreeSet<String> = corrections
        .iter()
        .map(|correction| format!("P-{}", correction.post))
        .collect();
    // One delivered mid-run was shown already: not repeated.
    let corrections: Vec<_> = corrections
        .into_iter()
        .filter(|correction| !is_delivered(correction.post))
        .collect();
    if !corrections.is_empty() {
        text += &heading("Corrections to your decisions");
        for correction in &corrections {
            // An owner's decision given as its own message is only named.
            let body = match owners.stand_in(correction.post) {
                Some(stand_in) => stand_in.to_string(),
                None => crate::cli::escape(&first_bytes(correction.body.trim(), CORRECTION_MAX)),
            };
            text += &format!(
                "- P-{} by {}, {}, corrects your P-{}: {}\n",
                correction.post,
                correction.sender,
                when(correction.at),
                correction.corrects,
                body
            );
        }
        text += "\n";
    }
    let mut rendered: Vec<i64> = delivered_post_revisions(store, &text)?
        .into_iter()
        .map(|(post, _)| post)
        .collect();
    rendered.extend(owners.below.iter().map(|message| message.post));
    let unstarted = unstarted::part(store, name, role, subject, &rendered, last.read_at)?;
    let room = role.headlines_max_bytes - unstarted.as_ref().map_or(0, |part| part.text.len());
    text.extend(unstarted.map(|part| part.text));
    let new_decisions: std::collections::BTreeSet<(u8, i64)> = written
        .iter()
        .filter_map(|(kind, id, _)| match kind.as_str() {
            "post" if !is_delivered(*id) => Some((0, *id)),
            "decision" => Some((1, *id)),
            _ => None,
        })
        .collect();
    let decided = hold(decisions(
        store,
        name,
        role,
        &about,
        Some(&new_decisions),
        &owners,
    )?)
    .text;
    let since = Since {
        seq: last.shown_seq,
        action: last.shown_action,
    };
    // The headlines give nothing the rest of the prompt does.
    let given = format!("{text}{decided}");
    text += &hold(headlines(
        store,
        name,
        room,
        &about,
        Some(last.session),
        Some(since),
        &corrected,
        &given,
    )?)
    .text;
    text += &decided;
    let rendered = part("Subject").to_string() + &brief.owners.texts().join("\n");
    text += &changed_lessons(store, name, role, subject, &rendered, &written)?;
    text += &met_part(store, name, role)?;
    for part_name in ["The factory now", "The ask"] {
        text += part(part_name);
    }
    Ok((text, shown_event, owners))
}

/// The `met` commitments of role `name` not yet listed, under their own
/// heading; empty when there are none. A resume, by the boundary prompt or
/// by one line, sends no commitments part, so these go on their own.
pub(crate) fn met_part(store: &Store, name: &str, role: &Role) -> Result<String, BriefError> {
    let met: Vec<String> = store.unlisted_met(name)?.iter().map(met_line).collect();
    if met.is_empty() {
        return Ok(String::new());
    }
    let left_out =
        |n| format!("{n} met commitments left out; `yard commitment list --state all`\n");
    let budget = role.commitments_max_bytes;
    Ok(fit("Commitments met", &met, budget, "", left_out).0.text)
}

/// The root of the thread `subject`'s posts are in, if it has one.
pub(super) fn thread_of(store: &Store, subject: Subject) -> Result<Option<i64>, BriefError> {
    Ok(match (subject.kind, subject.id) {
        (SubjectKind::Topic, Some(id)) => Some(id),
        // A park's topic is where its posts are.
        (SubjectKind::Park, Some(id)) => store.park_topic(&park_event(store, id)?)?,
        // A post may be in a topic, a root itself, or a standalone notice.
        (SubjectKind::Post, Some(id)) => {
            let post = store.post(id)?;
            match post.topic {
                Some(root) => Some(root),
                None => store.is_root(&post)?.then_some(post.id),
            }
        }
        _ => None,
    })
}

/// The new posts of a post subject's thread, once the session was delivered
/// one of them: [`new_on_topic`] gives them then. Empty otherwise.
fn beside_post(
    store: &Store,
    subject: Subject,
    new_posts: &std::collections::BTreeSet<i64>,
    delivered: &std::collections::BTreeSet<i64>,
) -> Result<std::collections::BTreeSet<i64>, BriefError> {
    let none = std::collections::BTreeSet::new();
    if subject.kind != SubjectKind::Post || delivered.is_empty() {
        return Ok(none);
    }
    let Some(root) = thread_of(store, subject)? else {
        return Ok(none);
    };
    let topic = store.topic(root)?;
    let ids: std::collections::BTreeSet<i64> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .map(|post| post.id)
        .collect();
    Ok(match ids.is_disjoint(delivered) {
        true => none,
        false => ids.intersection(new_posts).copied().collect(),
    })
}

/// What is new on a topic subject since the session's cursor: each post in
/// `new_posts` not written by the role, whole when it is addressed to the
/// role, tags it, replies to one of its posts or is by the one other
/// name subscribed to the thread, else one line, within
/// `subject_max_bytes`. None for a subject that is not a topic, or when
/// nothing is new: the caller shows the subject part then. `always` gives a
/// park's or a post's new posts even when none of its topic was delivered,
/// for a caller that shows no subject part. A post `owners` gives as a
/// message of its own has its head here, and no words.
#[allow(clippy::too_many_arguments)] // one caller, which holds each already
fn new_on_topic(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    new_posts: &std::collections::BTreeSet<i64>,
    delivered: &std::collections::BTreeSet<i64>,
    always: bool,
    owners: &Owners,
) -> Result<Option<String>, BriefError> {
    let Some(id) = thread_of(store, subject)? else {
        return Ok(None);
    };
    let topic = store.topic(id)?;
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let has_delivered = posts.iter().any(|post| delivered.contains(&post.id));
    // A park's or a post's subject part stands unless the session was
    // delivered a post of its topic: then what is new replaces it.
    if subject.kind != SubjectKind::Topic && !has_delivered && !always {
        return Ok(None);
    }
    let own: std::collections::BTreeSet<i64> = posts
        .iter()
        .filter(|post| post.sender == name)
        .map(|post| post.id)
        .collect();
    // A reply names no addressee: in a thread of two, the other's post is
    // to the role and whole; once a third name is in, it is a line.
    let subscribers = store.subscribers(id)?;
    let pair: Option<&str> = match subscribers.iter().any(|sub| sub == name) {
        true => match &subscribers
            .iter()
            .filter(|sub| *sub != name)
            .collect::<Vec<_>>()[..]
        {
            [other] => Some(other.as_str()),
            _ => None,
        },
        false => None,
    };
    let now = store.now();
    let mut whole_entries: Vec<String> = Vec::new();
    let entries: Vec<String> = posts
        .iter()
        .filter(|post| new_posts.contains(&post.id) || owners.is_below(post.id))
        .filter(|post| post.sender != name)
        .filter_map(|post| {
            let whole = owners.stand_in(post.id).is_some()
                || post.addressee == name
                || post.tags.iter().any(|tag| tag == name)
                || post.reply_to.is_some_and(|to| own.contains(&to))
                || pair == Some(post.sender.as_str());
            if whole {
                whole_entries.push(post_entry(post, None, owners));
                None
            } else {
                Some(format!(
                    "{}{}\n",
                    post_headline_head(
                        post,
                        post.revision,
                        &crate::store::age_words(now.0 - post.at.0)
                    ),
                    crate::cli::escape(&first_bytes(post.brief_body().trim(), HEADLINE_TEXT_MAX))
                ))
            }
        })
        .collect();
    let lines = entries.len();
    if entries.is_empty() && whole_entries.is_empty() {
        // Nothing new, but a post was delivered: the subject part would
        // give it again, so it is left out, not put back.
        return Ok(has_delivered.then(String::new));
    }
    let head = heading("What is new");
    let footer = match lines {
        0 => String::new(),
        _ => format!(
            "\nA line is a post that is not addressed to you; `yard read --topic {}` for its text.\n",
            topic.root.id
        ),
    };
    // A post that is addressed to the role, tags it or replies to its post
    // is given whole, outside the budget; only the lines are cut.
    let whole: String = whole_entries.concat();
    let room = role
        .subject_max_bytes
        .saturating_sub(head.len() + footer.len() + whole.len() + 1);
    let left_out = format!("new posts left out; `yard read --topic {}`", topic.root.id);
    Ok(Some(format!(
        "{head}{whole}{}{footer}\n",
        first_and_newest(&entries, room, &left_out)
    )))
}

/// What is new on park `seq` to a session that was last shown the ticket's
/// events up to `after`: the park's report when the park is after it, then
/// the ticket's other events after it, within `subject_max_bytes`. Empty
/// when there is neither: nothing the session holds is sent again.
fn new_on_park(
    store: &Store,
    role: &Role,
    seq: i64,
    after: i64,
    seen: bool,
) -> Result<(String, Option<i64>), BriefError> {
    let event = park_event(store, seq)?;
    let budget = role.subject_max_bytes;
    let report = match !seen {
        true => format!(
            "Park E-{}, {}:\n{}\n\n",
            event.seq,
            when(event.at),
            cut(&event.payload.to_string(), budget / 4)
        ),
        false => String::new(),
    };
    let rows = store.events(event.ticket)?;
    let rows: Vec<&crate::store::EventRow> = rows
        .iter()
        .filter(|row| row.seq > after && row.seq != event.seq)
        .collect();
    let lines: Vec<String> = rows.iter().map(|row| event_line(row)).collect();
    if report.is_empty() && lines.is_empty() {
        return Ok((String::new(), None));
    }
    // The newest event the part lists, the report's included.
    let newest = rows
        .last()
        .map(|row| row.seq)
        .into_iter()
        .chain((!report.is_empty()).then_some(event.seq))
        .max();
    let head = heading("Subject");
    let events = match lines.is_empty() {
        true => String::new(),
        false => {
            let intro = format!("Events on {} since you last ran:\n", event.ticket);
            let room = budget.saturating_sub(head.len() + report.len() + intro.len() + 1);
            let left_out = format!("events left out; `yard events {}`", event.ticket);
            intro + &first_and_newest(&lines, room, &left_out)
        }
    };
    Ok((
        format!("{}\n\n", format!("{head}{report}{events}").trim_end()),
        newest,
    ))
}

/// The lessons of `name` matching `subject` that were added, replaced or
/// retired among `written`, within `lessons_matched_max_bytes`; empty when
/// none were. `rendered` is the subject part, for `tool:` scopes.
fn changed_lessons(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    rendered: &str,
    written: &[(String, i64, String)],
) -> Result<String, BriefError> {
    let mut entries = Vec::new();
    let mut shortened = false;
    for (kind, id, op) in written.iter().rev() {
        if kind != "lesson" {
            continue;
        }
        let lesson = store.lesson(*id)?;
        if lesson.role != name || !store.lesson_matches_in(&lesson, subject, rendered)? {
            continue;
        }
        let what = match (op.as_str(), lesson.replaces) {
            ("retired", _) => "retired".to_string(),
            (_, Some(old)) => format!("replaces L-{old}"),
            _ => "added".to_string(),
        };
        let text = lessons::subject_lesson(&lesson.text);
        shortened |= text != lesson.text;
        entries.push(format!(
            "- L-{} {what}: {}\n",
            lesson.id,
            crate::cli::escape(&text)
        ));
    }
    if entries.is_empty() {
        return Ok(String::new());
    }
    // `--history` lists retired lessons too, and takes no `--subject`.
    let command = format!("`yard lesson list --role {name} --history`\n");
    let full = match shortened {
        true => format!("Full text: {command}"),
        false => String::new(),
    };
    let left_out = |n| format!("{n} lesson changes left out; {command}");
    let mut text = fit(
        "Lessons changed since you last ran",
        &entries,
        role.lessons_matched_max_bytes.saturating_sub(full.len()),
        "",
        left_out,
    )
    .0
    .text;
    text.insert_str(text.len() - 1, &full);
    Ok(text)
}
