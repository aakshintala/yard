//! The ticket page's Overview: the ticket's text by section, then Details (console-api.md,
//! "The ticket page").

use rune::{El, TextStyle, Tx, col, el, row, text};
use rune_kit::Kit;

use super::{
    Kind, Ticket, capital, heading, known, listed, open, prose, reading, section, toggle_builder,
};
use crate::client::ticket::{Detail, Edge, Urgent};
use crate::ui::channel::{self, Place};
use crate::ui::{State, home, links, tickets};

/// A link that opens in the system's browser.
fn web(key: String, words: String, url: String, k: &Kit) -> El {
    text(words.clone())
        .font(reading(k))
        .color(k.c.text_base)
        .wrap()
        .role("link")
        .label(words)
        .on_press(move |st: &mut State, tx: &mut Tx| crate::platform::open_url(st, tx, &url))
        .key(key)
}

/// A milestone or a label: a link that opens Tickets with only it set, on the tab that holds
/// this ticket ("A filtered arrival", D-713-1).
fn filter(value: String, key: String, kind: Kind, k: &Kit) -> El {
    let milestone = key == "ticket-milestone";
    text(value.clone())
        .font(reading(k))
        .color(k.c.text_base)
        .wrap()
        .role("link")
        .label(value.clone())
        .on_press(move |st: &mut State| {
            let filter = if milestone {
                tickets::Filter::Milestone(value.clone())
            } else {
                tickets::Filter::Label(value.clone())
            };
            tickets::arrive(st, filter, tickets::Tab::of(kind));
        })
        .key(key)
}

/// The Overview: what changes, the problem, Done when, "For the builder" folded, then Details. A
/// ticket whose text has none of the headings shows it whole, as written, and one with any of them
/// leaves out what stands before the first (D-1493-1).
pub(super) fn overview(t: &Ticket, d: &Detail, at: u64, k: &Kit, device: &crate::ui::Device) -> El {
    let known = known(t, d);
    let mut out = col().key("ticket-overview").w_full().gap(28.0);
    let said = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    // A heading with nothing under it is still there: its field is an empty string, not null.
    let changes = if d.after.is_some() {
        &d.after
    } else {
        &d.summary
    };
    if let Some(words) = said(changes) {
        out = out.child(
            section("ticket-after", "What changes", None, k).child(prose(
                format!("{}-after", t.id),
                &words,
                &known,
                k,
            )),
        );
    }
    if let Some(p) = said(&d.problem) {
        out = out.child(section("ticket-problem", "Problem", None, k).child(prose(
            format!("{}-problem", t.id),
            &p,
            &known,
            k,
        )));
    }
    let headed =
        d.after.is_some() || d.problem.is_some() || d.has_done_when || !d.done_when.is_empty();
    if let Some(words) = said(&d.intro).filter(|_| !headed) {
        out = out.child(col().key("ticket-text").w_full().child(prose(
            format!("{}-text", t.id),
            &words,
            &known,
            k,
        )));
    }
    if !d.done_when.is_empty() {
        out = out.child(done_when(d, &known, k));
    }
    if headed && !d.sections.is_empty() {
        out = out.child(builder(t, d, at, &known, k));
    }
    out.child(section("ticket-details", "Details", None, k).child(listed(
        "ticket-facts",
        facts(t, d, k),
        k,
    )))
    .children(super::comments::view(t, d, k, device))
}

fn done_when(d: &Detail, known: &links::Known, k: &Kit) -> El {
    let ticked = Kind::of(d) == Kind::Done && super::head::close_reason(d).is_none();
    let n = if ticked { d.done_when.len() } else { 0 };
    let mut s = section(
        "ticket-done-when",
        "Done when",
        Some(format!("{n} of {}", d.done_when.len())),
        k,
    );
    let who = confirmation(d);
    for (i, line) in d.done_when.iter().enumerate() {
        let svg = if ticked {
            &crate::ui::icons::BOX_TICKED
        } else {
            &crate::ui::icons::BOX
        };
        let mut mark = rune::icon(svg, reading(k).size)
            .color(k.c.text_muted)
            .label(if ticked { "Done" } else { "Not done" })
            .key(format!("done-box-{i}"));
        if ticked {
            // Hover and focus show it; a screen reader reads it as the box's description.
            mark = mark
                .focusable(true)
                .help(who.clone())
                .description(who.clone());
        }
        s = s.child(
            row()
                .w_full()
                .gap(8.0)
                .child(mark)
                .child(prose(format!("{}-done-{i}", d.id), line, known, k).grow(1.0)),
        );
    }
    s
}

/// "For the builder": one folded row holding every other section of the ticket's text, in order.
fn builder(t: &Ticket, d: &Detail, at: u64, known: &links::Known, k: &Kit) -> El {
    const NAME: &str = "For the builder";
    let mut s = col().w_full().gap(12.0).child(
        row()
            .key("ticket-builder")
            .w_full()
            .min_h(32.0)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(NAME)
            .expanded(t.builder)
            .on_press(toggle_builder(at))
            .child(
                text(NAME)
                    .font(heading(k))
                    .color(k.c.text_base)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(crate::ui::icons::fold(
                t.builder,
                reading(k).size,
                k.c.text_faint,
            )),
    );
    if t.builder {
        let mut all = col().key("ticket-builder-text").w_full().gap(20.0);
        for (i, part) in d.sections.iter().enumerate() {
            let mut one = col().w_full().gap(6.0);
            if part.title != NAME {
                let font = TextStyle {
                    weight: 600.0,
                    ..reading(k)
                };
                one = one.child(
                    text(part.title.clone())
                        .font(font)
                        .color(k.c.text_base)
                        .wrap(),
                );
            }
            all =
                all.child(one.child(prose(format!("{}-section-{i}", t.id), &part.text, known, k)));
        }
        s = s.child(all);
    }
    s
}

/// The Details rows, a fact with no value left out.
fn facts(t: &Ticket, d: &Detail, k: &Kit) -> Vec<El> {
    let said = |s: String| text(s).font(reading(k)).color(k.c.text_base).wrap();
    let kind = Kind::of(d);
    let mut list: Vec<(&str, El)> = vec![(
        "State",
        row()
            .gap(6.0)
            .center_y()
            .child(kind.mark(k))
            .child(said(kind.word().into())),
    )];
    if let Some(pr) = d.pr {
        let fact = match &d.pr_url {
            Some(url) => web("ticket-pr".into(), format!("#{pr}"), url.clone(), k),
            None => said(format!("#{pr}")),
        };
        list.push(("Pull request", fact));
    }
    if let Some(url) = &d.pr_url {
        list.push((
            "Changes",
            web(
                "ticket-changes".into(),
                "Files changed".into(),
                format!("{url}/files"),
                k,
            ),
        ));
    }
    if let (Some(n), Some(url)) = (d.issue, &d.issue_url) {
        list.push((
            "Issue",
            web("ticket-issue".into(), format!("#{n}"), url.clone(), k),
        ));
    }
    let editable = super::picks::allowed(d);
    if let Some(m) = d.milestone() {
        list.push(("Milestone", filter(m, "ticket-milestone".into(), kind, k)));
    } else if editable {
        list.push(("Milestone", said("None".into())));
    }
    if let Some(r) = &d.review {
        let mut words = format!("Round {}", r.round.max(1));
        if !r.tier_words.is_empty() {
            words = format!("{}, {}", capital(&r.tier_words), words.to_lowercase());
        }
        if r.findings_open > 0 {
            words.push_str(&format!(", {} open", r.findings_open));
        }
        list.push(("Review", said(words)));
    }
    if let Some(u) = d.urgent() {
        // Its `t-<n>` is a link, as in any of the page's text.
        let words = match u {
            Urgent::Own(Some(why)) => format!("Urgent: {why}"),
            Urgent::FixesMain => "Urgent: fixes main".into(),
            Urgent::WaitedOn(id) => format!("Urgent: {id} waits for it"),
            Urgent::Own(None) | Urgent::Unsaid => "Urgent".into(),
        };
        list.push((
            "Priority",
            el().key("ticket-priority").w_full().child(prose(
                format!("{}-priority", t.id),
                &words,
                &known(t, d),
                k,
            )),
        ));
    } else if editable {
        list.push((
            "Priority",
            said(
                if d.priority.as_deref() == Some("low") {
                    "Low"
                } else {
                    "Normal"
                }
                .into(),
            )
            .key("ticket-priority"),
        ));
    }
    if !d.labels.is_empty() {
        let labels = d
            .labels
            .iter()
            .map(|l| filter(l.clone(), format!("ticket-label-{l}"), kind, k));
        list.push(("Labels", col().gap(6.0).children(labels)));
    } else if editable {
        list.push(("Labels", said("None".into())));
    }
    let filed = match (
        d.filed_at().map(crate::ui::when),
        d.filed_by.as_deref().map(home::name),
    ) {
        (Some(at), Some(by)) => Some(format!("{at}, by {by}")),
        (Some(at), None) => Some(at),
        (None, by) => by.map(|by| format!("By {by}")),
    };
    if let Some(words) = filed {
        list.push(("Filed", said(words).key("ticket-filed")));
    }
    if !d.shelves.is_empty() {
        let shelves = d.shelves.iter().map(|s| match &s.direct {
            Some(role) => direct(&s.title, role, t, k),
            None => said(s.title.clone()).key(format!(
                "ticket-shelf-{}",
                s.work.as_deref().unwrap_or("general")
            )),
        });
        list.push(("On the shelf", col().gap(6.0).children(shelves)));
    }
    for (name, group, edges) in [
        ("Waits on", "waits", &d.blocked_by),
        ("Holds up", "holds", &d.blocks),
    ] {
        if !edges.is_empty() {
            list.push((
                name,
                col()
                    .w_full()
                    .gap(6.0)
                    .children(edges.iter().map(|e| edge(e, group, k))),
            ));
        }
    }
    list.into_iter()
        .map(|(label, value)| {
            let mut r = row()
                .w_full()
                .flex_wrap()
                .gap(12.0)
                .py(9.0)
                .child(
                    text(label)
                        .font(reading(k))
                        .color(k.c.text_muted)
                        .min_w(112.0),
                )
                .child(value.grow(1.0).min_w(0.0).max_w_full());
            let pick = match label {
                "Priority" => Some(super::picks::Which::Priority),
                "Milestone" => Some(super::picks::Which::Milestone),
                "Labels" => Some(super::picks::Which::Labels),
                _ => None,
            };
            if let Some(which) = pick.filter(|_| editable) {
                let at = t.at;
                r = r.child(
                    text("Change")
                        .font(reading(k))
                        .color(k.c.text_accent)
                        .role("link")
                        .label(format!("Change {label}"))
                        .on_press(move |st: &mut State| super::picks::open(st, at, which))
                        .key(format!("ticket-change-{}", label.to_lowercase())),
                );
            }
            r
        })
        .collect()
}

/// Who claimed a merged ticket and which review confirmed it, from what the read holds: the
/// claim step's source (else the host, as when yardd made the claim), the review's reviewers
/// and round.
fn confirmation(d: &Detail) -> String {
    let claim = d
        .phases
        .iter()
        .flat_map(|p| &p.steps)
        .find(|e| e.line().starts_with("Claimed"));
    let claimed = match (
        claim.filter(|e| !e.source.is_empty() && e.source != "yardd"),
        &d.host,
    ) {
        (Some(e), _) => Some(home::name(&e.source)),
        (None, Some(h)) => Some(h.clone()),
        (None, None) => None,
    };
    let confirmed = d.review.as_ref().map(|r| {
        let by = if r.reviewers.is_empty() {
            "a review".to_owned()
        } else {
            r.reviewers.join(", ")
        };
        format!("{by}, round {}", r.round.max(d.rounds).max(1))
    });
    match (claimed, confirmed) {
        (Some(c), Some(r)) => format!("Claimed by {c}. Confirmed by {r}."),
        (Some(c), None) => format!("Claimed by {c}. No review is recorded."),
        (None, Some(r)) => format!("Confirmed by {r}."),
        (None, None) => "Merged. The read records no claim and no review.".into(),
    }
}

/// A role's Direct shelf in "On the shelf": pressing it opens that role's Direct page. A retired
/// role, one the nav does not list, gets no press (D-1508-1).
fn direct(title: &str, role: &str, t: &Ticket, k: &Kit) -> El {
    // No slug holds an "@", so a role's key is never a channel's.
    let key = format!("ticket-shelf-@{role}");
    let words = text(title.to_owned())
        .font(reading(k))
        .color(k.c.text_base)
        .wrap();
    if !t.nav.as_ref().is_some_and(|n| n.role_ids().contains(role)) {
        return words.key(key);
    }
    let role = role.to_owned();
    words
        .role("button")
        .label(title.to_owned())
        .on_press(move |st: &mut State| channel::open(st, Place::Role(role.clone())))
        .key(key)
}

/// A ticket this one waits on, or that waits on it (D-327-4): its state's mark, id and title, a
/// closed one quiet; pressing it opens that ticket.
fn edge(e: &Edge, group: &str, k: &Kit) -> El {
    let kind = Kind::of_word(e.state.as_deref());
    let ink = if e.is_open() {
        k.c.text_base
    } else {
        k.c.text_muted
    };
    let id = e.ticket.clone();
    row()
        .key(format!("edge-{group}-{}", e.ticket))
        .w_full()
        .gap(8.0)
        .center_y()
        .role("button")
        .label(format!("{} {}", e.ticket, e.title))
        .on_press(move |st: &mut State| open(st, id.clone()))
        .child(kind.mark(k))
        .child(text(e.ticket.clone()).font(reading(k)).color(ink))
        .child(
            text(e.title.clone())
                .font(reading(k))
                .color(ink)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}
