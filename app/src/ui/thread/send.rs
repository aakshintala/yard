//! Sending replies and card answers, including attachment and draft settlement.
//! Edit this module when changing how a thread sends or settles a write.

use super::*;

/// [`keep_unsure_answers`] for a thread that is not open: adds `sent` for `post` to the copy
/// kept for the thread of console `origin`.
fn keep_closed_unsure(st: &mut State, origin: &str, id: u64, post: u64, sent: cards::Submitted) {
    let key = unsure_answers_key(origin, id);
    let mut kept =
        crate::prefs::get::<Vec<(u64, cards::Submitted)>>(&st.prefs, &key).unwrap_or_default();
    kept.retain(|(p, _)| *p != post);
    kept.push((post, sent));
    st.put(&key, &kept);
}

/// Sends the draft as a reply: uploads each file attached, then writes the reply with them once
/// every upload has gone. The draft stays until the console takes it, and a failed upload
/// leaves the reply unsent. The box's Send never answers a question card, whatever option is
/// picked on it: that is the card's own Send answer ([`send_answer`]).
///
/// The send is kept, by thread, before the request goes out (D-475-1): whichever screen of the
/// thread is open when the answer comes, or none, the answer settles it.
pub(crate) fn send(st: &mut State, id: u64) {
    if edit::active(st, id) {
        return edit::save(st, id, false);
    }
    send_as(st, id, Sending::Reply, false);
}

/// What [`send_as`] sends.
#[derive(Clone, Copy)]
enum Sending {
    /// The reply box's draft.
    Reply,
    /// The option picked on a question, with its card's note.
    Answer,
    /// The close of question `post` with its card's note alone.
    Close(u64),
}

/// The question card's Send answer: the option picked on it, the card's own note, and the
/// files attached in the box; the box's draft stays (t-1166). Nothing goes with no option picked.
pub(crate) fn send_answer(st: &mut State, id: u64, tx: &mut Tx) {
    if edit::blocked(st, id, tx) {
        return;
    }
    send_as(st, id, Sending::Answer, false);
}

/// A card's Close with note: the card's own note and the files attached in the box, choosing
/// nothing; the box's draft stays, as for [`send_answer`].
pub(crate) fn send_close(st: &mut State, id: u64, post: u64, tx: &mut Tx) {
    if edit::blocked(st, id, tx) {
        return;
    }
    send_as(st, id, Sending::Close(post), false);
}

/// Sends the draft, or a card's write as `send` says; `again` when it is the one sent by itself
/// after sign-in, which is not sent a third time.
fn send_as(st: &mut State, id: u64, send: Sending, again: bool) {
    let reply = matches!(send, Sending::Reply);
    let now = (st.device.now)();
    let wake = attach::waker(st.handle.clone());
    let dir = st.attached.clone();
    let Some(t) = find(st, id) else {
        return;
    };
    let origin = t.origin.clone();
    if st
        .card_writes
        .keys()
        .any(|(o, thread, _)| o == &origin && *thread == id)
    {
        return;
    }
    let Some(t) = find(st, id) else { return };
    // A card's write takes the box's files, which wait while the box holds an edit.
    if !reply && t.editing.is_some() {
        return;
    }
    if reply && t.editing.is_none() {
        mention::finish(t);
        t.before = t.draft.text.clone();
        // A name the send settled is kept with the draft, so a retry after a restart tags it.
        keep_draft(st, id);
    }
    let Some(t) = find(st, id) else {
        return;
    };
    let draft = rich::to_markdown(edit::reply_draft(t));
    let nav = t.nav.clone();
    let sendable = sendable(nav.as_ref(), edit::reply_draft(t));
    let tags = mention::tags(t);
    let skills = mention::sent_skills(t);
    let words = sendable.trim().to_owned();
    // The card written to, with the option picked on it; none for a close.
    let card: Option<(u64, Option<String>)> = match send {
        Sending::Reply => None,
        Sending::Answer => match &t.cards.pick {
            Some((post, key)) => Some((*post, Some(key.clone()))),
            None => return,
        },
        Sending::Close(post) => Some((post, None)),
    };
    // A card's note is its own field, not the reply box's draft (t-1166): the draft stays in
    // the box. Files attached in the box still go with it.
    let sent_note = card.as_ref().map(|(post, _)| {
        t.cards
            .kept_notes()
            .into_iter()
            .find(|(p, _)| p == post)
            .map(|(_, note)| note)
            .unwrap_or_default()
    });
    let (draft, words) = match &card {
        Some((post, _)) => (String::new(), t.cards.note(*post)),
        None => (draft, words),
    };
    let empty = match &card {
        None => words.is_empty() && t.files.is_empty(),
        Some((_, option)) => option.is_none() && words.is_empty(),
    };
    if empty || t.sending || t.checking() {
        return;
    }
    t.sending = true;
    t.error = None;
    t.unsure = None;
    if let Some((post, _)) = &card {
        t.cards.begin(*post);
        keep_unsure_answers(st, id);
    }
    let Some(t) = find(st, id) else { return };
    let (uid, origin) = (t.uid, t.origin.clone());
    let comment = t.comment.clone();
    let picks = t.pending.clone();
    let files = t.files.clone();
    let quoting = t.quoting;
    // Inside a Direct conversation a reply is to its role (t-1147).
    let addressee = match &t.read {
        Read::Ready(thread) => thread.direct_role.clone(),
        _ => None,
    };
    let kept = origin.clone();
    let key = unsure_key(&origin, id);
    let thread = (origin.clone(), id);
    // A plain reply is kept, by thread, before the request goes out: a screen opened while it is
    // out, or after a restart, holds Send and reads back. A card's write is the cards'.
    let number = if card.is_none() {
        st.sends += 1;
        let unsure = Unsure {
            draft: draft.clone(),
            words: words.clone(),
            picks: if comment.is_some() {
                picks.clone()
            } else {
                Default::default()
            },
            files: Vec::new(),
            attached: files.len(),
            at: now,
            send: st.sends,
            check: Check::Reading,
            read: None,
        };
        st.put(&key, &unsure);
        st.going.insert(thread.clone(), st.sends);
        if let Some(t) = find(st, id) {
            t.unsure = Some(unsure);
        }
        st.sends
    } else {
        st.unset(&key);
        0
    };
    let sent = words.clone();
    let carded = card.clone();
    let card_key = carded.as_ref().map(|(post, _)| (kept.clone(), id, *post));
    if let Some(key) = &card_key {
        st.card_writes
            .insert(key.clone(), sent_note.clone().unwrap_or_default());
    }
    let cleanup_key = card_key.clone();
    let passkey = std::sync::Arc::clone(&st.passkey);
    let (going, mine) = (thread.clone(), thread);
    let submitted_picks = picks.clone();
    let work = move |fetch: &dyn crate::client::Fetch| {
        let up = attach::upload(fetch, &origin, dir.as_deref(), &files, now, &wake);
        let wrote = match (&up.failed, &card) {
            (Some(_), _) => None,
            (None, Some((post, None))) => {
                Some(client::close(fetch, &origin, *post, &sent, &up.all()))
            }
            (None, Some((post, Some(key)))) => Some(client::answer(
                fetch,
                &*passkey,
                &origin,
                *post,
                key,
                &sent,
                &up.all(),
            )),
            (None, None) if comment.is_some() => {
                let c = comment.as_ref().unwrap();
                Some(crate::client::ticket::comment_body(
                    fetch,
                    &origin,
                    &c.ticket,
                    &sent,
                    picks.model.as_deref(),
                    picks.effort.as_deref(),
                    &up.all(),
                    &tags,
                    &skills,
                ))
            }
            (None, None) => Some(client::reply(
                fetch,
                &origin,
                id,
                &sent,
                &up.all(),
                quoting,
                &tags,
                &skills,
                addressee.as_deref(),
            )),
        };
        (up, wrote)
    };
    let started = super::super::run(st, work, move |st, (up, wrote), tx| {
        let to = Target::Reply(id);
        if let Some(key) = &card_key
            && st.card_writes.get(key) == sent_note.as_ref()
        {
            st.card_writes.remove(key);
        }
        let open = find_uid(st, id, uid).is_some();
        // Whether the kept send is still this one: a read-back may have settled it already.
        let ours = number != 0
            && crate::prefs::get::<Unsure>(&st.prefs, &key).is_some_and(|u| u.send == number);
        if number != 0 && st.going.get(&going) == Some(&number) {
            st.going.remove(&going);
        }
        if number != 0 {
            // Whichever screen of the thread is open now, its Send is held no longer.
            if let Some(t) = find(st, id) {
                t.sending = false;
            }
        } else if let Some(t) = find(st, id).filter(|t| t.origin == kept) {
            t.sending = false;
            t.cards.sending = false;
        }
        if open {
            attach::uploaded(st, to, &up);
        } else {
            attach::uploaded_closed(st, &draft_key(&kept, id), &up);
        }
        let ids = up.all();
        let settle = |st: &mut State| {
            if ours {
                st.unset(&key);
                if let Some(t) = find(st, id) {
                    t.unsure = None;
                }
            }
        };
        match wrote {
            // An upload failed: its chip says why and offers Retry.
            None => settle(st),
            Some(Ok(())) => {
                settle(st);
                settle_picks(st, id, &submitted_picks);
                if let Some((post, option)) = &carded {
                    let sent = sent_note.as_deref().unwrap_or_default();
                    if find(st, id).is_some() {
                        cards::closed(st, id, *post, sent);
                    } else {
                        let key = notes_key(&kept, id);
                        if let Some(mut notes) =
                            crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &key)
                        {
                            notes.retain(|(p, note)| *p != *post || note != sent);
                            if notes.is_empty() {
                                st.unset(&key);
                            } else {
                                st.put(&key, &notes);
                            }
                        }
                    }
                    if option.is_some()
                        && let Some(t) = find(st, id)
                    {
                        t.cards.pick = None;
                    }
                }
                taken(st, id, &draft, &ids, tx)
            }
            // A card's write nothing answered: the console may have it. The read that follows says.
            // Its files keep their ids: if it was taken they are its files, and if not they
            // are still unused.
            Some(Err(WriteError::NoAnswer)) if carded.is_some() => {
                if let Some((post, option)) = &carded {
                    let post = *post;
                    let sent = cards::Submitted {
                        close: option.is_none(),
                        draft,
                        note: sent_note.unwrap_or_default(),
                        files: ids,
                        at: now,
                    };
                    if find(st, id).is_some() {
                        cards::unsure(st, id, post, sent);
                    } else {
                        // The thread closed while the answer was out: keep what it sent for
                        // the read that follows the next visit.
                        keep_closed_unsure(st, &kept, id, post, sent);
                    }
                }
            }
            // Nothing answered: the console may have it. The kept send stays, with the files it
            // carried; the screen of the thread open now, if any, reads back, and one opened
            // later reads back on opening.
            Some(Err(WriteError::NoAnswer)) => {
                if ours && let Some(mut unsure) = crate::prefs::get::<Unsure>(&st.prefs, &key) {
                    unsure.files = ids;
                    st.put(&key, &unsure);
                    if let Some(t) = find(st, id) {
                        t.unsure = Some(unsure);
                    }
                    refresh(st, id);
                }
            }
            Some(Err(WriteError::SignIn)) if !again => {
                settle(st);
                let then: super::super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        send_as(st, id, send, true);
                    } else if let Some(t) = find_uid(st, id, uid) {
                        t.error = Some(WriteError::SignIn.line());
                    }
                });
                super::super::signin::refused(st, then);
            }
            Some(Err(e)) => {
                settle(st);
                if open {
                    attach::forget_ids(st, to);
                }
                match &carded {
                    Some((post, None)) => cards::close_refused(st, id, *post, e.line()),
                    Some((post, Some(_))) => cards::refused(st, id, *post, e.line()),
                    None => {
                        if let Some(t) = find(st, id) {
                            t.error = Some(e.line());
                        }
                    }
                }
            }
        }
    });
    if !started {
        if let Some(key) = cleanup_key {
            st.card_writes.remove(&key);
        }
        st.going.remove(&mine);
        if number != 0 {
            st.unset(&unsure_key(&mine.0, id));
        }
        if let Some(t) = find(st, id) {
            t.sending = false;
            t.unsure = None;
            t.error = Some(WriteError::NoAnswer.line());
        }
    }
}

/// Forget only the comment picks this successful send submitted; later edits stay queued.
pub(super) fn settle_picks(st: &mut State, id: u64, sent: &model_pick::Picked) {
    if let Some(t) = find(st, id).filter(|t| t.comment.is_some()) {
        if t.pending.model == sent.model {
            t.pending.model = None;
        }
        if t.pending.effort == sent.effort {
            t.pending.effort = None;
        }
    }
}

/// The console has the reply that `sent` was the draft of: that draft is done with, unless the
/// owner has written on since, whether or not the thread is still open.
pub(in crate::ui) fn taken(st: &mut State, id: u64, sent: &str, files: &[u64], tx: &mut Tx) {
    if let Some(t) = find(st, id) {
        let origin = t.origin.clone();
        let editing = t.editing.is_some();
        let draft = edit::reply_draft(t);
        if rich::to_markdown(draft) == sent {
            *draft = TextEdit::default();
            if !editing {
                t.before.clear();
                t.picked.clear();
            }
        }
        t.quoting = None;
        edit::drop_quote(st, &origin, id);
        attach::sent(st, Target::Reply(id), files);
        newest(st, id, tx);
        refresh(st, id);
        forget(st, &origin, id, sent);
    } else if let Some(origin) = st.kept() {
        edit::drop_quote(st, &origin, id);
        attach::sent_closed(st, &draft_key(&origin, id), files);
        forget(st, &origin, id, sent);
    }
}

/// The files of thread `id`'s draft, and where they are kept.
pub(in crate::ui) fn files(st: &mut State, id: u64) -> Option<(String, &mut Vec<Attached>)> {
    find(st, id).map(|t| (attach::key(&draft_key(&t.origin, id)), &mut t.files))
}

/// Whether thread `id`'s reply is sending.
pub(in crate::ui) fn busy(st: &mut State, id: u64) -> bool {
    find(st, id).is_some_and(|t| t.sending)
}

/// Drops the kept copy of a draft when it is the one `sent`.
fn forget(st: &mut State, origin: &str, id: u64, sent: &str) {
    let key = draft_key(origin, id);
    if crate::prefs::get::<String>(&st.prefs, &key).as_deref() == Some(sent) {
        st.unset(&key);
        st.unset(&mention::picked_key(&key));
        st.unset(&mention::unfinished_key(&key));
    }
}
