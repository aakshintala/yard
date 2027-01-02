//! The board's commands: `yard post`, `read`, `answer` and `wait`, and the
//! plain-text rendering of posts and topics they print.
//!
//! Edit it for: A change to how a post is written, read, answered or waited on
//! from the command line, or how a post prints.

use super::*;
use crate::StoreConfig;

pub(super) fn post_command(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let Command::Post(post) = command else {
        return Err(not_this_command(command));
    };
    let PostArgs {
        from,
        to,
        ask,
        fyi,
        kind,
        ticket,
        reply_to,
        text,
        text_file,
        reach,
        repo,
        doc,
        doc_ticket,
        replaces,
        major,
        tags,
        work,
        key,
        seen,
        files,
        file_ids,
        skills,
        card,
        card_body,
        page,
        quote,
    } = &**post;
    // An answer to a post that answers no question is stored as a plain reply
    // to it, which the output says (t-3268). Every other answer is unchanged.
    let plain_reply = *kind == PostKind::Answer
        && match reply_to {
            Some(id) => !store.answers_question(*id)?,
            None => false,
        };
    let kind = &if plain_reply { PostKind::Post } else { *kind };
    // `--direct` reads the card file here; through yardd the client
    // read it and sends its text.
    let card = match (card_body, card) {
        (Some(text), _) => Some(text.clone()),
        (None, Some(path)) => Some(
            std::fs::read_to_string(path)
                .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?,
        ),
        (None, None) => None,
    };
    let page = match (&page.body, &page.file) {
        (Some(text), _) => Some(text.clone()),
        (None, Some(path)) => Some(super::post_page::read(path)?),
        (None, None) => None,
    };
    // A quote is a post of the reply's own thread; a new root has
    // none (D-289-1, 2).
    if quote.is_some() && reply_to.is_none() {
        return Err(CliError::Usage(
            "--quote needs --reply-to: a post quotes only one of its own thread, \
             and a new thread has none"
                .into(),
        ));
    }
    if files.len() + file_ids.len() > crate::store::FILES_PER_POST {
        return Err(CliError::Usage(format!(
            "a post takes at most {} files",
            crate::store::FILES_PER_POST
        )));
    }
    let body = match (text, text_file.as_deref()) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => read_text(path, stdin)?,
        (None, None) => return Err(CliError::Usage("give --text or --text-file".into())),
    };
    if *kind == PostKind::Question {
        QuestionBody::parse_new(&body).map_err(|error| {
            CliError::Usage(format!(
                "a question's body is a JSON object with topic, keep_list, title, \
                     context, options (key, label, recommended, and body, the option's \
                     prose as paragraphs) and recommendation: {error}"
            ))
        })?;
    }
    if let Err(error) = super::post_refs::check(store, config, from, &body) {
        // A refused post stores no file: the uploads yardd staged for it go (t-606).
        store.discard_uploads(&file_ids[..], from)?;
        return Err(error);
    }
    let skills = match crate::skills::attach(config, skills) {
        Ok(skills) => skills,
        Err(reason) => {
            store.discard_uploads(&file_ids[..], from)?;
            return Err(CliError::Usage(reason));
        }
    };
    // A role says whether a role it names must act or only know (t-1466).
    let roles = config.park_routing().roles;
    // `all` is no role, so `--ask all` and `--fyi all` name nobody: on a reply
    // leaving the flag out reaches everyone, and on a root `--to all` does (t-3576).
    for (flag, names) in [("ask", ask), ("fyi", fyi)] {
        if names.iter().any(|name| name == "all") {
            store.discard_uploads(&file_ids[..], from)?;
            return Err(CliError::Usage(format!(
                "--{flag} all is refused: leave the flag out on a reply, or use --to all on a root"
            )));
        }
    }
    // A converted answer names its recipient as an answer does (t-3268).
    if *kind == PostKind::Post
        && !plain_reply
        && roles.contains(from)
        && let Some(name) = to.iter().chain(tags).find(|name| roles.contains(name))
    {
        store.discard_uploads(&file_ids[..], from)?;
        return Err(CliError::Usage(format!(
            "--to {name} is refused on a role's plain post: write --ask {name} when it must \
             act or answer, or --fyi {name} when it only needs to know"
        )));
    }
    // On a role's plain post `--fyi owner` is `--to owner` (console-api.md,
    // Informing a role): it joins the recipients as `--to owner` would, once
    // however often the owner is named, alongside any `--ask` or `--to` names.
    // The writer keeps `owner` out of `fyi`.
    let owner_fyi =
        fyi.iter().any(|name| name == OWNER) && *kind == PostKind::Post && roles.contains(from);
    let fyi_roles: Vec<String> = fyi
        .iter()
        .filter(|name| *name != OWNER || !owner_fyi)
        .cloned()
        .collect();
    // A reply to a post yardd wrote is read by yardd without a `--fyi`: it is
    // dropped here, and the output says so (t-3448).
    let yardd_reply = match reply_to {
        Some(id)
            if fyi_roles
                .iter()
                .any(|name| name.as_str() == crate::store::YARDD) =>
        {
            store.post(*id)?.sender == crate::store::YARDD
        }
        _ => false,
    };
    let fyi_roles: Vec<String> = fyi_roles
        .into_iter()
        .filter(|name| !(yardd_reply && name.as_str() == crate::store::YARDD))
        .collect();
    // The owner sits where `--to owner` would: after the `--to` names, before
    // the `--ask` ones, since the first name is the addressee.
    let mut named: Vec<String> = to.to_vec();
    if owner_fyi && !to.iter().chain(ask).any(|name| name == OWNER) {
        named.push(OWNER.to_string());
    }
    named.extend(ask.iter().cloned());
    let asked = (reach.is_some()
        || *major
        || repo.is_some()
        || doc.is_some()
        || doc_ticket.is_some()
        || replaces.is_some())
    .then(|| NewReach {
        reach: *reach,
        repo: repo.clone(),
        doc: doc.clone(),
        doc_ticket: *doc_ticket,
        replaces: *replaces,
        major: *major,
        repos: config.repos.keys().cloned().collect(),
    });
    // A converted answer to a post in a thread names its recipients as a
    // plain thread post does: they are tags (P-22946). One to a post in no
    // topic keeps the answer's syntax: one name or none.
    let recipient_kind = match (plain_reply, reply_to) {
        (true, Some(id)) if store.in_a_topic(*id)? => PostKind::Post,
        (true, _) => PostKind::Answer,
        (false, _) => *kind,
    };
    let (addressee, tags, deprecated) =
        recipients(recipient_kind, *reply_to, &named, tags, &roles, from)?;
    let tags = &tags;
    let new = NewPost {
        sender: from.clone(),
        addressee,
        kind: *kind,
        ticket: *ticket,
        reply_to: *reply_to,
        body,
    };
    // Filled here, before the post's transaction: a slow query holds no
    // write lock. A refused page leaves no post and no file.
    store.take_masks();
    let page = match page
        .map(|page| super::post_page::snapshot(store, from, *kind, &page))
        .transpose()
    {
        Ok(page) => page,
        Err(error) => {
            store.discard_uploads(&file_ids[..], from)?;
            return Err(error);
        }
    };
    // `--direct` stores the files here; through yardd the client
    // uploaded them first and sends their ids.
    let mut ids = file_ids.clone();
    for path in files {
        let bytes = std::fs::read(path)
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let row = store
            .add_file(
                &name,
                &bytes,
                from,
                &crate::settings::file_limits(config, store),
            )
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?;
        ids.push(row.id);
    }
    // The quote is checked in the post's transaction: a refused one
    // leaves no post behind.
    let write = || {
        store.joined(|| {
            let post = store.with_quote(*quote, || {
                if plain_reply {
                    store.write_converted_answer(
                        &new,
                        tags,
                        &fyi_roles,
                        (work.as_deref(), key.as_deref()),
                        asked.as_ref(),
                        *seen,
                        &[],
                    )
                } else {
                    store.write_post_fyi(
                        &new,
                        tags,
                        &fyi_roles,
                        (work.as_deref(), key.as_deref()),
                        asked.as_ref(),
                        *seen,
                        &[],
                    )
                }
            })?;
            let post = match &card {
                Some(card) => store.put_card(post, card)?,
                None => post,
            };
            if let Some(page) = &page {
                store.put_page(&post, page)?;
            }
            store.attach_files(post.id, &ids, from)?;
            // A decision post on a ticket mints its `D-<ticket>-<n>` id, which
            // `yard ticket place` names (t-1231, pipeline.md). It records only.
            let minted = match (post.kind, post.ticket) {
                (PostKind::Decision, Some(_)) => Some(store.mint_post_decision(&post)?.name()),
                _ => None,
            };
            // Read with the write, so no run that ends after it changes the answer.
            let reach = store.post_reach(&post)?;
            Ok::<_, StoreError>((post, minted, reach))
        })
    };
    let written = store.with_skills(from, skills, write);
    // A refused `--seen` stores nothing: not even the post's files (t-606).
    if let Err(StoreError::Stale { .. } | StoreError::BadSeen(_)) = written {
        store.discard_uploads(&ids, from)?;
    }
    let masks = store.take_masks();
    let (post, minted, reach) = match written {
        Err(StoreError::Stale {
            seen,
            newest,
            newer,
        }) => return stale_output(store, seen, newest, &newer),
        written => written.map_err(|error| in_no_topic(error, store))?,
    };
    let mut notes: Vec<String> = store
        .post_activations(&post)?
        .into_iter()
        .filter_map(|activation| match activation {
            crate::store::PostActivation::Unbudgeted(role) => Some(format!(
                "{role} was not started: it has activations on and no \
                 max_tokens_per_day in [roles.{role}]; it reads this post when \
                 something else starts it"
            )),
            crate::store::PostActivation::Starts(_) => None,
        })
        .collect();
    if yardd_reply {
        notes.insert(
            0,
            "yardd needs no --fyi: it reads a reply to its own post".to_string(),
        );
    }
    if plain_reply && let Some(id) = reply_to {
        notes.insert(
            0,
            format!("post {id} is not a question, so this answer is stored as a plain reply to it"),
        );
    }
    if let Some(reach) = &reach {
        let list = |names: &[String]| match names.is_empty() {
            true => "none".to_string(),
            false => names.join(", "),
        };
        notes.push(format!(
            "starts: {}; reads later: {}",
            list(&reach.starts),
            list(&reach.reads_later)
        ));
    }
    // The sender is told what was masked, never the value (t-1896).
    let kinds = masks.summary();
    if !kinds.is_empty() {
        notes.push(format!(
            "masked in the stored post: {}. The reader sees the mask; if they need \
             the value, tell them how to get it.",
            kinds.join(", ")
        ));
    }
    notes.extend(deprecated);
    notes.extend(plain_text_layout(&post.body));
    // A reply that asks the owner something tags the owner
    // (console-api.md): a question mark is not always a question, so
    // this only says so.
    if post.kind == PostKind::Post
        && post.body.contains('?')
        && !post.tags.iter().any(|tag| tag == OWNER)
        && config.role_names().contains(&post.sender.as_str())
        && let Some(root) = post.topic
        && store.subscribers(root)?.iter().any(|name| name == OWNER)
    {
        notes.push(
            "this reply holds a question mark and does not tag the owner, so the \
             owner is not notified of it; if it asks the owner anything, post it \
             with --to owner"
                .to_string(),
        );
    }
    // The minted id prints beside the post's: on its own line, since a
    // post's text is its id alone, which a caller passes on as `--reply-to`.
    let text = post.id.to_string();
    let mut value = serde_json::to_value(&post)?;
    if let Some(reach) = reach {
        value["starts"] = json!(reach.starts);
        value["reads_later"] = json!(reach.reads_later);
    }
    if let Some(name) = minted {
        notes.insert(
            0,
            format!("{name}: this decision's id, which `yard ticket place` takes"),
        );
        value["decision"] = json!(name);
    }
    Ok(Output {
        notes,
        ..Output::new(value, text)?
    })
}

/// The addressee and tags a post's `--to` names come to (console-api.md,
/// "Recipients"), with the line `--tag` prints while it is deprecated.
/// On a reply every name is a tag, except `all`, which leaves the reply as
/// it would be with no `--to` (t-3576); on an answer the one name, if any, is
/// the addressee; on any other post one name is its addressee, and with
/// several the first is the addressee for older readers and every one is
/// a tag, so each is subscribed and the tag rules hold for each. `all`
/// stands alone.
/// A post's addressee, its tags, and the deprecation line `--tag` prints.
pub(super) type Recipients = (Option<String>, Vec<String>, Option<String>);

pub(super) fn recipients(
    kind: PostKind,
    reply_to: Option<i64>,
    to: &[String],
    tagged: &[String],
    roles: &[String],
    from: &str,
) -> Result<Recipients, CliError> {
    let deprecated = (!tagged.is_empty()).then(|| {
        "--tag is deprecated and will be refused in the next release: \
         name each recipient with --to"
            .to_string()
    });
    let mut names: Vec<String> = Vec::new();
    for name in to.iter().chain(tagged) {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    if names.len() > 1 && names.iter().any(|name| name == "all") {
        return Err(CliError::Usage(
            "--to all stands alone: it names every name, so takes no other".into(),
        ));
    }
    let (addressee, tags) = match kind {
        PostKind::Post if reply_to.is_some() => (
            None,
            names.into_iter().filter(|name| name != "all").collect(),
        ),
        // On an answer `--to` is the question's writer, whether it came as
        // `--to` or as the deprecated `--tag`.
        PostKind::Answer => match names.as_slice() {
            [] => (None, Vec::new()),
            [one] => (Some(one.clone()), Vec::new()),
            _ => {
                return Err(CliError::Usage(
                    "an answer goes to its question's writer: give one --to or none".into(),
                ));
            }
        },
        // A root: every name is an addressee and a tag, except `all` and
        // names that are no role or owner (a lane, which tags no one),
        // which stay the addressee alone.
        _ => {
            // Only a role or the owner tags, so another sender's one name
            // stays the addressee alone, as it was.
            let taggable = (from == "owner" || roles.iter().any(|role| role == from))
                && names
                    .iter()
                    .all(|name| name == "owner" || roles.contains(name));
            let tags = if names.len() > 1
                || (taggable
                    && reply_to.is_none()
                    && (kind != PostKind::Alert
                        || names.first().is_some_and(|name| name == "owner")))
            {
                names.clone()
            } else {
                Vec::new()
            };
            (names.first().cloned(), tags)
        }
    };
    Ok((addressee, tags, deprecated))
}

/// A reply to a post in no topic stays refused. A post on a ticket has no
/// topic because it is a note, so the refusal names `yard note` for it.
fn in_no_topic(error: StoreError, store: &Store) -> CliError {
    if let StoreError::NotInTopic(id) = error
        && let Ok(post) = store.post(id)
        && let Some(ticket) = post.ticket
    {
        return CliError::Usage(format!(
            "{error}; a post on {ticket} is a note: use `yard note {ticket} --text <text>`"
        ));
    }
    error.into()
}

/// One post, picked up and given its files. `note` is a line printed after
/// it, such as why a post read by id has no topic.
fn one_post(store: &Store, id: i64, note: Option<String>) -> Result<Output, CliError> {
    let mut post = store.post(id)?;
    store.pick_up_as_caller(&[post.id])?;
    store.mark_close_notes([&mut post])?;
    let id = post.id;
    // A post in no topic says so in the value too, since --json prints only
    // the value: `topic` is null and `note` carries the explanation.
    let output = match note {
        Some(note) => {
            let text = format!("{}\n{note}", post_text(&post));
            Output::raw(
                serde_json::json!({"topic": null, "note": note, "post": post}),
                text,
            )?
        }
        None => Output::raw(&post, post_text(&post))?,
    };
    file::with_files(store, output, &[id])
}

pub(super) fn read_command(command: &Command, store: &Store) -> Result<Output, CliError> {
    let Command::Read(ReadArgs {
        for_name,
        after,
        kind,
        open_questions,
        open_topics,
        work,
        decisions,
        ticket,
        repo,
        owner,
        all,
        by,
        since,
        id,
        history,
        topic,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    if *history {
        let id = id.ok_or_else(|| CliError::Usage("--history needs --id".into()))?;
        return super::post_edits::history(store, id);
    }
    // The socket skips clap's conflicts, so the refusal is repeated here.
    if *decisions && topic.is_some() && after.is_some() {
        return Err(CliError::Usage(
            "--after with --topic and --decisions: --decisions takes no --after".into(),
        ));
    }
    match (id, topic, for_name) {
        (None, None, name) if let Some(slug) = work => {
            let mut topics = store.open_topics_in(slug)?;
            let name = name.as_deref().unwrap_or_default();
            topics.sort_by_key(|topic| !topic.unread_by(name));
            let text = topics
                .iter()
                .map(|topic| open_topic_line(topic, name))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(topics, text)
        }
        (Some(id), _, _) => one_post(store, *id, None),
        (None, topic, name) if *owner => {
            // The socket skips clap's `requires` and conflicts.
            let alone = topic.is_none() && name.is_none() && ticket.is_none();
            if !*decisions || !alone || repo.is_some() || by.is_some() {
                return Err(CliError::Usage(OWNER_USAGE.into()));
            }
            store.atomically(|| {
                let rulings = store.owner_rulings(*all)?;
                let new = new_decisions(store)?;
                let text = new
                    .iter()
                    .cloned()
                    .chain(rulings.iter().map(crate::store::OwnerRuling::line))
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut value: Value = rulings
                    .iter()
                    .map(crate::store::OwnerRuling::json)
                    .collect();
                if let Value::Array(items) = &mut value {
                    items.splice(..0, new.into_iter().map(Value::String));
                }
                Output::new(value, text)
            })
        }
        (None, Some(_), _) if by.is_some() => Err(CliError::Usage(BY_USAGE.into())),
        (None, None, None) if let Some(role) = by => {
            // The socket skips clap's `requires` and conflicts.
            if ticket.is_some() || repo.is_some() {
                return Err(CliError::Usage(BY_USAGE.into()));
            }
            let from = since.map_or(Timestamp(0), |since| since.from(store.now()));
            if !*decisions {
                // What a headline's left-out line names (roles.md,
                // section 10).
                let writes = store.role_writes_since(role, from)?;
                let now = store.now();
                let text = writes
                    .iter()
                    .map(|write| crate::brief::write_line(write, now))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Output::new(writes, text);
            }
            // The read and the move of `seen_at` stand or fall together.
            store.atomically(|| {
                let listed = store.decisions_by(role, from)?;
                let new = new_decisions(store)?;
                let text = new
                    .iter()
                    .cloned()
                    .chain(
                        listed
                            .iter()
                            .map(|decision| crate::brief::role_decision_line(role, decision)),
                    )
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut value = serde_json::to_value(&listed)?;
                if let Value::Array(items) = &mut value {
                    items.splice(..0, new.into_iter().map(Value::String));
                }
                Output::new(value, text)
            })
        }
        (None, topic, None)
            if *decisions && (ticket.is_some() || repo.is_some() || topic.is_some()) =>
        {
            // What is asked is read first and the new decisions after, in
            // one transaction: a read that fails moves nothing.
            store.atomically(|| {
                let mut lines = Vec::new();
                if let Some(ticket) = ticket {
                    lines.extend(crate::brief::ticket_decision_lines(store, *ticket)?);
                }
                if let Some(repo) = repo {
                    lines.extend(crate::brief::repo_decision_lines(store, repo)?);
                }
                if let Some(topic) = topic {
                    lines.extend(crate::brief::topic_decision_lines(store, *topic)?);
                }
                lines.splice(..0, new_decisions(store)?);
                let text = lines.join("\n");
                Output::new(lines, text)
            })
        }
        (None, Some(id), _) => {
            let read = match after {
                Some(above) => store.topic_after(*id, *above),
                None => store.topic(*id).map(|topic| {
                    let newest = topic
                        .replies
                        .last()
                        .map_or(topic.root.id, |post| post.id.max(topic.root.id));
                    (topic, newest)
                }),
            };
            let (mut topic, newest) = match read {
                Err(crate::store::StoreError::NotInTopic(_)) => {
                    let note = format!("post {id} has no topic: a topic starts at a root post");
                    return one_post(store, *id, Some(note));
                }
                result => result?,
            };
            store.mark_close_notes(&mut topic.replies)?;
            let ids: Vec<i64> = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .map(|post| post.id)
                .collect();
            // `--after` shows only the posts above it; 0 is the whole thread.
            // The posts shown are the ones picked up and given their files.
            let above = after.unwrap_or(0);
            let shown: Vec<i64> = ids.iter().copied().filter(|&id| id > above).collect();
            store.pick_up_as_caller(&shown)?;
            let text = format!("{}\nseen: {newest}", topic_lines(&topic, above));
            let mut value = serde_json::to_value(&topic)?;
            if after.is_some() {
                if topic.root.id <= above {
                    value["root"] = Value::Null;
                }
                value["replies"] = serde_json::to_value(
                    topic
                        .replies
                        .iter()
                        .filter(|post| post.id > above)
                        .collect::<Vec<_>>(),
                )?;
            }
            value["seen"] = json!(newest);
            file::with_files(store, Output::new(value, text)?, &shown)
        }
        (None, None, Some(name)) if *decisions => store.atomically(|| {
            let answers = store.owner_answers(name)?;
            let session = store.session_answers(name)?;
            let new = new_decisions(store)?;
            let lines = new.iter().cloned().chain(answers.iter().map(|answer| {
                let signed = answer.how();
                let passkey = answer.passkey.as_deref().unwrap_or("-");
                let holds = if answer.holds { "holds" } else { "replaced" };
                format!("{}\t{signed}\t{passkey}\t{holds}", post_line(&answer.post))
            }));
            let text = lines
                .chain(session.iter().map(|answer| match store.withheld(answer) {
                    Some(withheld) => withheld.line(),
                    None => session_answer_line(answer),
                }))
                .collect::<Vec<_>>()
                .join("\n");
            let mut value = serde_json::to_value(&answers)?;
            if let Value::Array(items) = &mut value {
                items.splice(..0, new.into_iter().map(Value::String));
                items.extend(session.iter().map(|answer| match store.withheld(answer) {
                    Some(withheld) => json!(withheld),
                    None => json!(answer),
                }));
            }
            Output::new(value, text)
        }),
        (None, None, Some(name)) if *open_topics => {
            let mut topics = store.open_topics(name)?;
            // The ones with a post the name has not read first.
            topics.sort_by_key(|topic| !topic.unread_by(name));
            let text = topics
                .iter()
                .map(|topic| open_topic_line(topic, name))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(topics, text)
        }
        (None, None, Some(name)) => {
            let mut posts = store.read_posts(&PostFilter {
                addressee: name,
                after: after.unwrap_or(0),
                kind: *kind,
                open_questions: *open_questions,
            })?;
            let ids: Vec<i64> = posts.iter().map(|post| post.id).collect();
            store.pick_up_for(name, &ids)?;
            store.mark_close_notes(&mut posts)?;
            file::with_files(store, Output::new(posts.clone(), post_lines(&posts))?, &ids)
        }
        (None, None, None) => Err(CliError::Usage("read needs --for, --id or --topic".into())),
    }
}

pub(super) fn answer_command(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let Command::Answer(AnswerArgs {
        ticket,
        by,
        text,
        text_file,
        owner_said,
        said_at,
        then,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    let said = match owner_said {
        Some(words) => Some((words, owner_said_at(store, config, by, said_at)?)),
        None => None,
    };
    let answer = match (text, text_file.as_deref(), &said) {
        (Some(text), _, _) => text.clone(),
        (None, Some(path), _) => read_text(path, stdin)?,
        (None, None, Some((words, _))) => (*words).clone(),
        (None, None, None) => String::new(),
    };
    if answer.trim().is_empty() {
        return Err(CliError::Service("the answer is blank".to_string()));
    }
    // Only a ticket whose open park is the question pass's park, or a
    // job's `question` park, takes an answer: the park and
    // `questions.done` go in together, so an answer cannot land between
    // them and be parked over. The open park is read as `yard unpark`
    // reads it, the last stop with no release after it, so a move or any
    // other record after the park leaves it answerable (t-1073).
    let last_park = |rows: &[EventRow]| {
        let open =
            crate::store::open_stop(rows).map(|at| (rows[at].seq, Event::from_row(&rows[at])));
        match open {
            Some((seq, Ok(Event::Parked(report))))
                if matches!(report.reason, ParkReason::Questions | ParkReason::Question) =>
            {
                Ok((seq, report.reason))
            }
            _ => Err(format!(
                "{ticket} has no unanswered questions: it is not parked on questions \
                 or a question"
            )),
        }
    };
    store.ticket(*ticket)?;
    let open = store.kept_stop(*ticket)?;
    let rows: Vec<_> = open.into_iter().map(|stop| stop.row).collect();
    let (park, reason) = last_park(&rows).map_err(CliError::Service)?;
    // A default answer runs the node that asked again: it is
    // recorded as that node, so a head an earlier send-back left
    // standing cannot read the node as done.
    let mut then = then.clone();
    if let (None, ParkReason::Question) = (&then, reason) {
        let asked = store
            .newest_question(*ticket)?
            .map_or_else(String::new, |asked| asked.node);
        let pipeline = crate::conductor::Pipeline::default_pipeline();
        if !asked.is_empty() && pipeline.refuse_then(&asked, &asked).is_none() {
            then = Some(asked);
        }
    }
    if let Some(then) = &then {
        if reason != ParkReason::Question {
            return Err(CliError::Service(format!(
                "`--then {then}`: only a job's `question` park sends the ticket to \
                 another node"
            )));
        }
        let asked = store
            .newest_question(*ticket)?
            .map_or_else(String::new, |asked| asked.node);
        let pipeline = crate::conductor::Pipeline::default_pipeline();
        if let Some(refused) = pipeline.refuse_then(then, &asked) {
            return Err(CliError::Service(refused));
        }
    }
    let answered = match reason {
        ParkReason::Question => Event::QuestionAnswered {
            by: by.to_string(),
            then,
        },
        // Questions asked beside an estimate over `split_lines` send the
        // ticket back to the questions pass, which splits or goes on.
        _ if store.split_pending(*ticket)? => Event::QuestionAnswered {
            by: by.to_string(),
            then: Some(store.questions_node(*ticket)?),
        },
        _ => Event::QuestionsAnswered { by: by.to_string() },
    }
    .to_row()?;
    let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
    // Checked again in the write's transaction: the park read above
    // may have been released since.
    let before = |_: &[EventRow]| {
        let rows: Vec<_> = store
            .kept_stop(*ticket)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|stop| stop.row)
            .collect();
        match last_park(&rows) {
            Ok(now) if now == (park, reason) => Ok(Vec::new()),
            Ok(_) => Err(format!(
                "{ticket}'s park changed while the answer was written"
            )),
            Err(error) => Err(error),
        }
    };
    let events = |_: &crate::store::Decision| vec![answered, unparked];
    let decision = match said {
        Some((_, said_at)) => store.record_owner_answer(
            &OwnerSaid {
                ticket: Some(*ticket),
                topic: None,
                text: &answer,
                recorded_by: by,
                said_at,
            },
            before,
            events,
        )?,
        None => store.record_answer(
            *ticket,
            crate::store::DecisionKind::Role,
            by,
            answer.trim(),
            before,
            events,
        )?,
    };
    let text = match store.not_for_a_ticket(&decision)? {
        Some(note) => format!(
            "{} recorded; {ticket} stays parked: {note}",
            decision.name()
        ),
        None if owner_said.is_some()
            && store.answer_state(&decision)? == crate::store::LifeState::Pending =>
        {
            format!(
                "{} recorded; {ticket} stays parked until the owner confirms it on the console",
                decision.name()
            )
        }
        None => format!("{} recorded; {ticket} may run again", decision.name()),
    };
    Output::new(decision, text)
}

/// How often a wait reads the board: two a second at most.
pub(super) const POLL: Duration = Duration::from_millis(500);

/// What a request that may block reads the store through: its own store, or
/// in `yardd` the one connection blocked requests share.
pub(crate) trait Reads {
    fn read<R>(&self, read: impl FnOnce(&Store) -> R) -> Result<R, StoreError>;
}

impl Reads for Store {
    fn read<R>(&self, read: impl FnOnce(&Store) -> R) -> Result<R, StoreError> {
        Ok(read(self))
    }
}

/// Where a wait takes its time from: the clock that sets its deadline, and
/// the sleep between reads. A test passes its own, so it moves both.
pub(crate) struct Pace<'a> {
    pub(crate) clock: &'a dyn Clock,
    pub(crate) sleep: &'a dyn Fn(Duration),
}

impl Pace<'static> {
    /// The host's clock and real sleeps.
    pub(crate) fn real() -> Pace<'static> {
        Pace {
            clock: &SystemClock,
            sleep: &std::thread::sleep,
        }
    }
}

/// One ask of `yardd`: the request and how long the answer may take.
pub(super) type Ask<'a> = dyn FnMut(&Request, Option<Duration>) -> Result<Output, CliError> + 'a;

/// The first pause before `yard wait` asks `yardd` again, and the longest.
pub(super) const RETRY_FIRST: Duration = Duration::from_secs(1);
pub(super) const RETRY_MAX: Duration = Duration::from_secs(30);

/// How long the one ask of a `--timeout 0` wait may take: that wait has no
/// time left to bound it, and is asked once so that it returns a post that is
/// there already.
pub(super) const ASK_ZERO: Duration = Duration::from_secs(1);

/// `yard wait` through `yardd`, asked again while `yardd` gives no answer
/// ([`CliError::Unreachable`]), as across a restart: after 1 s, doubling to
/// 30 s, with one line to `warn` per retry. Each ask keeps `--after`, so no
/// post is skipped or given twice. `--timeout` bounds the whole wait: the
/// first ask carries it as given, each retry what is left of it (rounded down
/// to a whole second), no ask starts once it has run out, and `ask` is given
/// only the time left to take in all, so a `yardd` that accepts and says
/// nothing, or answers a byte at a time, does not hold the wait past it. An
/// ask that is cut off at the deadline ([`CliError::TimedOut`]) reached
/// `yardd`: the wait ends empty, and an answer that comes after the cut is
/// never read. When the time runs out and the last ask did not reach `yardd`,
/// the wait fails with [`CliError::WaitUnreachable`]. Any other error is
/// returned at once.
pub(super) fn wait_retrying(
    pace: &Pace<'_>,
    request: &Request,
    ask: &mut Ask<'_>,
    warn: &mut dyn FnMut(&str),
) -> Result<Output, CliError> {
    let deadline = match &request.command {
        // A timeout too long to count from now sets no deadline here:
        // `yardd` refuses it, and that answer is returned as it is.
        Command::Wait(WaitArgs { timeout, .. }) => timeout.and_then(|secs| {
            pace.clock
                .monotonic()
                .checked_add(Duration::from_secs(secs))
        }),
        _ => None,
    };
    let mut request = request.clone();
    let mut pause = RETRY_FIRST;
    // When the first failed ask ended, and what the last one said.
    let mut down: Option<(Duration, String)> = None;
    loop {
        let now = pace.clock.monotonic();
        let left = deadline.map(|deadline| deadline.saturating_sub(now));
        if let (Some(Duration::ZERO), Some((since, error))) = (left, &down) {
            return Err(CliError::WaitUnreachable(format!(
                "yardd was unreachable for {}s when --timeout ran out: {error}",
                now.saturating_sub(*since).as_secs()
            )));
        }
        if let (Some(left), Some(_), Command::Wait(WaitArgs { timeout, .. })) =
            (left, &down, &mut request.command)
        {
            *timeout = Some(left.as_secs());
        }
        let within = left.map(|left| match (left.is_zero(), &down) {
            (true, None) => ASK_ZERO,
            _ => left,
        });
        let error = match ask(&request, within) {
            Err(CliError::Unreachable(error)) => error,
            // Cut off at the deadline while `yardd` held the wait: the wait
            // ended with nothing for the waiter, as `yardd` would have ended it.
            Err(CliError::TimedOut(_)) => {
                return Output::new(
                    json!({ "posts": Vec::<Post>::new(), "seen": json!({}) }),
                    String::new(),
                );
            }
            answer => return answer,
        };
        let now = pace.clock.monotonic();
        let since = down.as_ref().map_or(now, |(since, _)| *since);
        down = Some((since, error.clone()));
        let left = deadline.map(|deadline| deadline.saturating_sub(now));
        if left == Some(Duration::ZERO) {
            continue;
        }
        let sleep = left.map_or(pause, |left| left.min(pause));
        warn(&format!("{error}; asking again in {sleep:?}"));
        (pace.sleep)(sleep);
        pause = (pause * 2).min(RETRY_MAX);
    }
}

/// `yard wait`: the posts for `for_name` once there are any, or nothing at
/// the timeout. `gone` reports that the waiter has left, so it stops.
pub(crate) fn wait_output(
    store: &Store,
    pace: &Pace<'_>,
    for_name: &str,
    after: i64,
    timeout: Option<u64>,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    let timeout = timeout.map(Duration::from_secs);
    let posts = wait_for_posts(store, pace, for_name, after, timeout, gone)?;
    woken_output(store, for_name, posts)
}

/// What a wait that found `posts` answers, recording them picked up.
pub(crate) fn woken_output(
    store: &Store,
    for_name: &str,
    mut posts: Vec<Post>,
) -> Result<Output, CliError> {
    store.mark_close_notes(&mut posts)?;
    store.pick_up_for_wait(
        for_name,
        &posts.iter().map(|post| post.id).collect::<Vec<_>>(),
    )?;
    // The newest post printed from each topic: what a reply in it passes
    // as `--seen` (contracts.md, Board).
    let mut seen = std::collections::BTreeMap::new();
    for post in &posts {
        let newest = seen.entry(post.topic.unwrap_or(post.id)).or_insert(post.id);
        *newest = (*newest).max(post.id);
    }
    let text = std::iter::once(post_lines(&posts))
        .filter(|lines| !lines.is_empty())
        .chain(seen.iter().map(|(topic, id)| format!("seen: {topic} {id}")))
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(json!({ "posts": posts, "seen": seen }), text)
}

/// `yard post` refused as stale: exit 3, the newer posts in the `read`
/// format, then the line saying what to pass next.
pub(super) fn stale_output(
    store: &Store,
    seen: i64,
    newest: i64,
    newer: &[Post],
) -> Result<Output, CliError> {
    let mut newer = newer.to_vec();
    store.mark_close_notes(&mut newer)?;
    let newer = newer.as_slice();
    let ids: Vec<i64> = newer.iter().map(|post| post.id).collect();
    let mut output = file::with_files(
        store,
        Output::new(
            json!({ "error": "stale", "newer": newer, "seen": newest }),
            post_lines(newer),
        )?,
        &ids,
    )?;
    output.text = format!(
        "{}\nnewer posts since {seen}; read them and post again with --seen {newest}",
        output.text
    );
    output.code = 3;
    Ok(output)
}

/// The posts for `addressee` or `all` with an id above `after` that were
/// written by the deadline, oldest first. The deadline is the clock's time
/// at the start plus the timeout, and a post was written by it when its `at`
/// is no later. So a read that comes after the deadline still returns a post
/// written before it, and leaves out one written after it.
pub(crate) fn wait_for_posts(
    reads: &impl Reads,
    pace: &Pace<'_>,
    addressee: &str,
    after: i64,
    timeout: Option<Duration>,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Vec<Post>, CliError> {
    let deadline = timeout
        .map(|timeout| {
            i64::try_from(timeout.as_millis())
                .ok()
                .and_then(|millis| pace.clock.now().0.checked_add(millis))
                .map(Timestamp)
                .ok_or_else(|| {
                    CliError::Usage(format!(
                        "--timeout {} is too long to count from now",
                        timeout.as_secs()
                    ))
                })
        })
        .transpose()?;
    let filter = PostFilter {
        addressee,
        after,
        kind: None,
        open_questions: false,
    };
    loop {
        let posts: Vec<Post> = reads
            .read(|store| store.read_posts(&filter))??
            .into_iter()
            .filter(|post| deadline.is_none_or(|deadline| post.at.0 <= deadline.0))
            .collect();
        if !posts.is_empty() {
            return Ok(posts);
        }
        if gone() || deadline.is_some_and(|deadline| pace.clock.now().0 >= deadline.0) {
            return Ok(Vec::new());
        }
        (pace.sleep)(POLL);
    }
}

/// The posts as `yard read` prints them: one line each.
pub(super) fn post_lines(posts: &[Post]) -> String {
    posts.iter().map(post_line).collect::<Vec<_>>().join("\n")
}

/// An owner answer recorded in session, in the columns of [`post_line`]:
/// the decision's name, when the owner said it, `owner`, the role that
/// recorded it, `owner_session`, the ticket or `-`, the topic or `-`, the
/// words escaped; then `in_session`, its state (`pending`, `holds`,
/// `used`, `expired`, `ended`, `replaced`), what was asked, what it covers
/// and its life.
pub(super) fn session_answer_line(answer: &crate::store::SessionAnswer) -> String {
    let decision = &answer.decision;
    let ticket = decision.ticket.map_or("-".to_string(), |t| t.to_string());
    let topic = decision.topic.map_or("-".to_string(), |id| id.to_string());
    format!(
        "{}\t{}\towner\t{}\towner_session\t{ticket}\t{topic}\t{}\tin_session\t{}\t{}\t{}\t{}",
        decision.name(),
        decision.said_at.map_or(0, |at| at.0),
        decision.recorded_by.as_deref().unwrap_or("-"),
        escape(&decision.text),
        answer.state.word(),
        escape(answer.record.asked_line()),
        escape(answer.record.covers_line()),
        escape(&answer.record.life_line()),
    )
}

/// A post's text as the CLI prints it: the body, then a blank line and the
/// detail when it has one, then a blank line and the card's text form under
/// `Card:` when it has one.
pub(super) fn post_text(post: &Post) -> String {
    let text = match post.detail.as_deref().filter(|detail| !detail.is_empty()) {
        Some(detail) => format!("{}\n\n{detail}", post.body),
        None => post.body.clone(),
    };
    let text = match post.edited {
        true => format!("{text}\n\nEdited (revision {})", post.revision),
        false => text,
    };
    let text = match &post.card_text {
        Some(card) => format!("{text}\n\nCard:\n{card}"),
        None => text,
    };
    match post.fyi.is_empty() {
        true => text,
        false => format!("{text}\n\nfyi: {}", post.fyi.join(", ")),
    }
}

/// One post: id, at, sender, addressee, kind, ticket or `-`, reply_to or `-`,
/// and the body and detail ([`post_text`]) escaped, tab-separated.
pub(super) fn post_line(post: &Post) -> String {
    let ticket = post
        .ticket
        .map_or("-".to_string(), |ticket| ticket.to_string());
    let reply_to = post.reply_to.map_or("-".to_string(), |id| id.to_string());
    format!(
        "{}\t{}\t{}\t{}\t{}\t{ticket}\t{reply_to}\t{}",
        post.id,
        post.at.0,
        post.sender,
        post.addressee_shown(),
        post.kind.word(),
        escape(&post_text(post))
    )
}

/// A topic as `yard read --topic` prints it: `topic`, the root's id,
/// `open` or `closed` and its subscribers (`-` with none); then each post
/// in the `read` format. Only the posts with an id above `above` (`--after`;
/// 0 for all) are printed.
pub(super) fn topic_lines(topic: &Topic, above: i64) -> String {
    let state = match topic.open {
        true => "open",
        false => "closed",
    };
    let state = format!("{state}\t{}", topic.others(""));
    let mut lines = vec![format!("topic\t{}\t{state}", topic.root.id)];
    lines.extend(
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .filter(|post| post.id > above)
            .map(post_line),
    );
    lines.join("\n")
}

/// One open topic as `yard read --open-topics` prints it for `name`: root
/// id, kind, ticket or `-`, the other subscribers comma-separated or `-`,
/// `unread` when a post came after the name's own last one or `-` (always
/// `-` when no name reads), and the
/// root's first line escaped, tab-separated.
pub(super) fn open_topic_line(topic: &Topic, name: &str) -> String {
    let root = &topic.root;
    let ticket = root
        .ticket
        .map_or("-".to_string(), |ticket| ticket.to_string());
    // A renamed thread shows its title in place of the root's first line.
    let first = match &topic.stored_title {
        Some(title) => title.clone(),
        None => root.headline(),
    };
    format!(
        "{}\t{}\t{ticket}\t{}\t{}\t{}",
        root.id,
        root.kind.word(),
        topic.others(name),
        match !name.is_empty() && topic.unread_by(name) {
            true => "unread",
            false => "-",
        },
        escape(&first)
    )
}

/// A body on one line: backslash, newline, tab and carriage return become
/// `\\`, `\n`, `\t` and `\r`, so the line reverses to the body.
pub(crate) fn escape(body: &str) -> String {
    let mut escaped = String::with_capacity(body.len());
    for c in body.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The warning `yard post` prints when a body looks written as plain text
/// (contracts.md, Board): the first line outside a ``` or ~~~ fence that
/// starts with two or more spaces and is neither a list item nor a list
/// item's continuation, or that holds a run of three or more spaces between
/// two other characters and is not a table row. A tab is not a space.
pub(super) fn plain_text_layout(body: &str) -> Option<String> {
    let mut fence: Option<char> = None;
    let mut list = false;
    // Markdown ends a line at `\r\n`, `\n` or a lone `\r`.
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in body.lines().enumerate() {
        let rest = line.trim_start_matches(' ');
        let opens = |c: char| rest.chars().take_while(|&x| x == c).count() >= 3;
        if let Some(c) = fence {
            if opens(c) {
                fence = None;
            }
            continue;
        }
        if let Some(c) = ['`', '~'].into_iter().find(|&c| opens(c)) {
            fence = Some(c);
            // A fence with no indent is not part of a list item: it ends the list.
            if rest.len() == line.len() {
                list = false;
            }
            continue;
        }
        if rest.trim().is_empty() {
            continue;
        }
        let indent = line.len() - rest.len();
        let item = list_item(rest);
        if item {
            list = true;
        } else if indent == 0 {
            list = false;
        }
        let indented = indent >= 2 && !list;
        let run = !rest.starts_with('|') && rest.trim_end_matches(' ').contains("   ");
        if indented || run {
            let shown: String = line.chars().take(40).collect();
            return Some(format!(
                "line {} looks laid out as plain text (\"{shown}\"): a post's body is \
                 Markdown, which collapses spaces; put it inside a ``` fence",
                index + 1
            ));
        }
    }
    None
}

/// Whether `line`, its indent removed, starts a Markdown list item: `- `,
/// `* `, `+ `, or digits then `. ` or `) `.
pub(super) fn list_item(line: &str) -> bool {
    if ["- ", "* ", "+ "]
        .iter()
        .any(|marker| line.starts_with(marker))
    {
        return true;
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") "))
}

pub(super) fn read_text(path: &Path, stdin: &mut dyn Read) -> Result<String, CliError> {
    if path.as_os_str() == "-" {
        let mut text = String::new();
        stdin.read_to_string(&mut text).map_err(CliError::Body)?;
        return Ok(text);
    }
    std::fs::read_to_string(path).map_err(CliError::Body)
}
