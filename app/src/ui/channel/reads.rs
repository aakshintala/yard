//! Reading and refreshing the open channel.

use super::*;

/// Reads immediately when the open channel is pulled beyond its top.
pub(in crate::ui) fn pulled(st: &mut State) -> bool {
    let Some(c) = find(st) else { return false };
    let offset = c.reach.get().map_or(0.0, |r| r[0]);
    if !crate::ui::pull::pulled(offset, &mut c.pull_armed) || c.pull_busy {
        return false;
    }
    c.pull_busy = true;
    load(st, None);
    true
}

/// Reads the newest page again on the page's schedule, unless a read of it is out. Returns
/// whether a read started.
pub(in crate::ui) fn tick(st: &mut State) -> bool {
    if !unread::drawn(st) {
        return false;
    }
    match find(st) {
        Some(c) if c.fresh.is_none() => {
            load(st, None);
            true
        }
        _ => false,
    }
}

/// Remember a hidden channel and refresh it as soon as it is drawn again.
pub(in crate::ui) fn uncover(st: &mut State) -> bool {
    let drawn = unread::drawn(st);
    let Some(c) = find(st) else { return false };
    if !drawn {
        c.covered = true;
        c.clear_seek();
        return false;
    }
    if !c.covered || c.fresh.is_some() {
        return false;
    }
    c.covered = false;
    load(st, None);
    true
}

/// Reads a page of threads: the newest with no `before`, else the page older than it.
pub(super) fn load(st: &mut State, before: Option<i64>) {
    let (Some(handle), Some(origin)) = (st.handle.clone(), st.kept()) else {
        return;
    };
    let since = crate::ui::signin::signed(st);
    let Some(c) = find(st) else {
        return;
    };
    let place = c.place.clone();
    c.origin = origin.clone();
    if before.is_some() {
        c.older = true;
    }
    if before.is_none() {
        c.round += 1;
        c.fresh = Some(c.round);
        // A read that starts after a send with no answer is the one that checks it.
        if let Some(u) = c.unsure.as_mut().filter(|u| u.check != Check::Missing) {
            u.read = Some(c.round);
        }
    }
    let round = c.round;
    // The oldest and newest kept rows, while the older of them are to be read again.
    let kept = (before.is_none() && c.recheck)
        .then(|| Some((c.rows.first()?.id, c.rows.last()?.id)))
        .flatten();
    let shown = Arc::clone(&c.shown);
    // The send this read checks, when there is one.
    let probe = c
        .unsure
        .clone()
        .filter(|u| before.is_none() && u.check != Check::Missing);
    let fetch = Arc::clone(&st.fetch);
    let asked = place.clone();
    let spawned = rune::task::spawn("channel", move || {
        let answer = match &asked {
            Place::Channel(channel, _) => topics::get(&*fetch, &origin, channel, before),
            Place::Role(role) => crate::client::direct::get(&*fetch, &origin, role, before),
        };
        let mut proof = match (&answer, &probe) {
            (Ok(page), Some(u)) => prove(&*fetch, &origin, page, u),
            _ => Proof::default(),
        };
        if let Some(u) = &probe
            && let Some(dest) = &u.destination
        {
            let same = match &asked {
                Place::Role(role) => dest.strip_prefix("role:") == Some(role.as_str()),
                Place::Channel(channel, _) if dest != "owner:*" && !dest.starts_with("role:") => {
                    *channel
                        == if dest.is_empty() {
                            topics::Channel::General
                        } else {
                            topics::Channel::Work(dest.clone())
                        }
                }
                _ => false,
            };
            if !same {
                let result = if let Some(role) = dest.strip_prefix("role:") {
                    crate::client::direct::get(&*fetch, &origin, role, None)
                } else {
                    let target = if dest.is_empty() || dest == "owner:*" {
                        topics::Channel::General
                    } else {
                        topics::Channel::Work(dest.clone())
                    };
                    topics::get(&*fetch, &origin, &target, None)
                };
                let mut destination_proof = result
                    .as_ref()
                    .map(|page| prove(&*fetch, &origin, page, u))
                    .unwrap_or_default();
                // An unaddressed send can be General or Direct with the triage role. If General
                // did not find it, check all the owner's threads before offering Send again.
                let result = if dest == "owner:*"
                    && result.as_ref().is_ok_and(|page| {
                        !page
                            .topics
                            .iter()
                            .any(|r| u.sent(r, &destination_proof.full))
                    })
                    && !destination_proof.failed
                {
                    let all = topics::owner_threads(&*fetch, &origin).map(|mut page| {
                        page.topics.retain(|row| row.work.is_none());
                        page
                    });
                    destination_proof = all
                        .as_ref()
                        .map(|page| prove(&*fetch, &origin, page, u))
                        .unwrap_or_default();
                    all
                } else {
                    result
                };
                proof.destination =
                    Some((result, destination_proof.full, destination_proof.failed));
            }
        }
        if let (Ok(page), None) = (&answer, before) {
            proof.standing = direct::read(&*fetch, &origin, page);
        }
        proof.session = since;
        if let (Ok(page), Some(kept)) = (&answer, kept) {
            proof.caught = Some(visit::catch_up(
                &*fetch, &origin, &asked, page, kept, &shown,
            ));
        }
        handle.update(move |st, _| landed(st, &asked, before, round, answer, proof));
    });
    if spawned.is_err() {
        landed(
            st,
            &place,
            before,
            round,
            Err(ReadError::NoAnswer),
            Proof::default(),
        );
    }
}

pub(super) fn landed(
    st: &mut State,
    asked: &Place,
    before: Option<i64>,
    round: u64,
    answer: Result<Page, ReadError>,
    proof: Proof,
) {
    #[cfg(test)]
    {
        st.landed += 1;
    }
    let now = st.clock;
    let Some(c) = find(st).filter(|c| c.place.key() == asked.key()) else {
        // A page under another one takes no answer: it reads again once it is on top.
        for (_, s) in st.conversation_screens_mut() {
            if let Screen::Channel(c) = s
                && c.place.key() == asked.key()
            {
                c.older &= before.is_none();
                if before.is_none() && c.round == round {
                    c.fresh = None;
                    c.pull_busy = false;
                }
            }
        }
        return;
    };
    if round < c.ended_round {
        return;
    }
    let mut sent = false;
    if before.is_none() {
        // A read superseded by a newer one is out of date, and may predate a thread just sent.
        if c.round != round {
            return;
        }
        c.fresh = None;
        c.pull_busy = false;
        if let Some(u) = c.unsure.as_mut().filter(|u| u.read == Some(round)) {
            u.read = None;
            let (checked, full, failed, standing) = match &proof.destination {
                Some((result, full, failed)) => (result, full, *failed, None),
                None => (&answer, &proof.full, proof.failed, proof.standing.as_ref()),
            };
            match checked {
                Err(_) => u.check = Check::Failed,
                Ok(page) if page.topics.iter().any(|r| u.sent(r, full)) => sent = true,
                // On a role's page the send is a reply in the standing topic.
                Ok(_) if standing.is_some_and(|s| u.said(&s.posts)) => sent = true,
                // A thread that may be it, or the standing topic, could not be read: the answer
                // is not known, so the send is not offered again.
                Ok(_) if failed || standing.is_some_and(|s| s.posts.is_err()) => {
                    u.check = Check::Failed
                }
                Ok(_) => u.check = Check::Missing,
            }
        }
    }
    if sent && let Some(u) = c.unsure.take() {
        // The thread is there: the draft that sent it is done with, unless it was edited since.
        let current = c.draft.sending(&c.names);
        if current.text == u.text
            && u.destination.as_ref().is_none_or(|dest| {
                *dest == send::destination(&current)
                    || (dest.is_empty() && c.draft.named().contains(&Named::Channel(None)))
            })
        {
            c.draft = c.blank();
        }
        keep(st);
        attach::sent(st, Target::NewThread, &u.files);
    }
    if find(st).is_some_and(|c| !c.checking()) {
        let _ = st.prefs.remove(&asked.unsure_key());
    }
    let Some(c) = find(st).filter(|c| c.place.key() == asked.key()) else {
        return;
    };
    let standing = proof.standing;
    match (answer, before) {
        (Ok(mut page), None) => {
            // What an ended session read is not joined to what this one reads.
            if std::mem::replace(&mut c.session, proof.session) != proof.session
                && matches!(c.read, Read::Ready)
            {
                c.rows.clear();
                c.messages.clear();
                c.next_before = None;
                c.read = Read::Loading;
            }
            // The standing topic is the conversation, drawn as its messages, not as an entry.
            c.standing = page.standing;
            let told = page.unread;
            page.topics.retain(|r| Some(r.id) != page.standing);
            let mut moved = false;
            if page.threads != c.threads {
                c.threads = std::mem::take(&mut page.threads);
                moved = true;
            }
            if page.marked != c.unread_marks {
                c.unread_marks = std::mem::take(&mut page.marked);
                moved = true;
            }
            if let Some(s) = standing {
                match s.posts {
                    Ok(posts) if posts != c.messages => {
                        c.messages = posts;
                        moved = true;
                    }
                    Ok(_) => {}
                    // The conversation cannot be shown, and a page without it would read as
                    // an empty one: the page fails and offers to try again. A read again that
                    // fails keeps the messages drawn.
                    Err(_) if !matches!(c.read, Read::Ready) => {
                        c.read = Read::Failed;
                        return;
                    }
                    Err(_) => {}
                }
            } else if !c.messages.is_empty() {
                c.messages.clear();
                moved = true;
            }
            // Older threads already read stay, below the newest page, when the page still meets
            // them; else more than a page has arrived between, and they are read again.
            let oldest = page.topics.first().map(|r| r.id);
            let meets = page.next_before.is_none()
                || oldest.is_some_and(|a| c.rows.iter().any(|o| o.id >= a));
            let reader = (!meets && !c.rows.is_empty())
                .then(|| visit::reader(c))
                .flatten();
            let mut rows: Vec<Row> = c
                .rows
                .iter()
                .filter(|o| meets && oldest.is_some_and(|a| o.id < a))
                .filter(|o| page.topics.iter().all(|r| r.id != o.id))
                .cloned()
                .collect();
            let mut next = if rows.is_empty() {
                page.next_before
            } else {
                c.next_before
            };
            if let Some(mut caught) = proof.caught {
                c.recheck = !caught.done;
                if meets && !caught.rows.is_empty() {
                    // The pages read again stand for the kept rows from their cursor up.
                    let from = caught.next.map_or(0, |at| u64::try_from(at).unwrap_or(0));
                    rows.retain(|r| r.id < from);
                    if rows.is_empty() {
                        next = caught.next;
                    }
                    caught.rows.retain(|r| {
                        page.topics.iter().all(|n| n.id != r.id) && Some(r.id) != c.standing
                    });
                    rows.append(&mut caught.rows);
                }
            }
            // What the console says is read is read here, on the older rows too.
            if let Some(u) = &told {
                let first = u.oldest.unwrap_or(u64::MAX);
                for r in rows.iter_mut().filter(|r| r.id < first) {
                    (r.unread, r.marked) = (false, false);
                }
            }
            rows.extend(page.topics);
            // The reader's thread went with the older rows: the list opens at its foot.
            if let Some(id) = reader
                && rows.iter().all(|r| r.id != id)
                && c.messages.iter().all(|m| m.id != id)
            {
                c.restore = Some(visit::Scroll::Foot);
            }
            // The console counts the whole channel; with no word from it, the rows are all there is.
            (c.count, c.oldest) = match told {
                Some(u) => (u.count, u.oldest),
                None => (
                    rows.iter().filter(|r| r.new_replies()).count() as u32,
                    rows.iter().find(|r| r.new_replies()).map(|r| r.id),
                ),
            };
            if let Some(all) = c.all.as_mut() {
                all.mask(&mut rows, &mut c.count, &mut c.oldest);
            }
            c.reads += 1;
            // Nothing is redrawn, or placed again, for a read that found nothing new.
            if moved || rows != c.rows || next != c.next_before || !matches!(c.read, Read::Ready) {
                c.rows = rows;
                c.next_before = next;
                c.relaid();
            }
            c.read = Read::Ready;
        }
        // The rows this page was to join were dropped since it was asked for.
        (Ok(_), Some(before)) if c.next_before != Some(before) => c.older = false,
        (Ok(page), Some(_)) => {
            c.relaid();
            let mut rows = page.topics;
            rows.retain(|r| c.rows.iter().all(|o| o.id != r.id) && Some(r.id) != c.standing);
            // A page read before the press brings back the marks it cleared.
            if let Some(all) = c.all.as_mut() {
                all.hide_older(&mut rows);
            }
            rows.append(&mut c.rows);
            c.rows = rows;
            c.next_before = page.next_before;
            c.older = false;
            c.seek_fails = 0;
            c.seek_due = None;
        }
        // Older threads that fail to read stay unread; reaching the top again asks again.
        (Err(_), Some(_)) => {
            let reach = c.reach.get();
            c.relaid();
            c.older = false;
            if c.seek.is_some() {
                c.seek_fails = c.seek_fails.saturating_add(1);
                c.seek_due = Some(
                    now + match c.seek_fails {
                        1 => 1.0,
                        2 => 2.0,
                        _ => 10.0,
                    },
                );
                c.seek_reach = reach;
            }
        }
        // A read again that fails keeps what is drawn.
        (Err(_), None) if matches!(c.read, Read::Ready) => {}
        (Err(_), None) => c.read = Read::Failed,
    }
    if before.is_none() {
        direct::settled(st);
    }
}

pub(in crate::ui) fn refresh_host(st: &mut State) {
    load(st, None);
}

pub(super) fn reload(st: &mut State) {
    if let Some(c) = find(st) {
        c.read = Read::Loading;
    }
    load(st, None);
}

/// The top of the list is on screen: read the page of older threads, when there is one.
pub(in crate::ui) fn top_shown(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    if let (Some(before), false, Read::Ready) = (c.next_before, c.older, &c.read) {
        load(st, Some(before));
    }
}
