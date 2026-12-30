//! Triage brief inputs and rendering.
//!
//! Edit this module when changing how triage briefs are assembled.

use super::*;

/// What a triage brief says to do (console-api.md ticket 16), in the briefs
/// dir; shown in its subject part.
pub(crate) const TRIAGE_FILE: &str = "triage.md";
/// A charter's line in a triage brief is cut at this many bytes.
const CHARTER_LINE_MAX: usize = 200;
/// A thread's title in a triage brief is cut at this many bytes, and at
/// the second when the room is short.
const TITLE_LINE_MAX: usize = 140;
const SHORT_TITLE_MAX: usize = 40;

/// A configured role as a triage brief lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleLine {
    pub(crate) name: String,
    /// The role's display name (console-api.md, Display names); empty with
    /// none.
    pub(crate) display: String,
    /// The first line of its charter that is not a heading; empty with none.
    pub(crate) charter: String,
    /// False for a role with `activations` on and no `max_tokens_per_day`,
    /// which a role cannot tag.
    pub(crate) budget: bool,
}

/// What a triage brief needs beyond the store: `briefs/triage.md` and the
/// configured roles.
#[derive(Debug, Clone, Default)]
pub(crate) struct Triage {
    pub(crate) text: String,
    pub(crate) roles: Vec<RoleLine>,
}

/// What a triage brief needs for `subject` of role `name`: read from the
/// briefs dir only when the subject is a note started for triage, so a
/// briefs dir without `triage.md` still serves every other activation.
pub(crate) fn triage_for(
    store: &Store,
    config: &crate::config::Config,
    name: &str,
    subject: Subject,
) -> Result<Triage, String> {
    if triage_note(store, name, subject)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(Triage::default());
    }
    let path = config.jobs.briefs.join(TRIAGE_FILE);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let names = store.role_names().map_err(|error| error.to_string())?;
    let mut roles = role_lines(config, &names);
    if let Some(group) = config
        .shared_charters
        .values()
        .find(|group| group.members.iter().any(|member| member == name))
    {
        for role in &mut roles {
            if role.name != name && group.members.contains(&role.name) {
                role.charter.clear();
            }
        }
    }
    Ok(Triage { text, roles })
}

/// Each configured role, in config order, with its display name from
/// `names` and its charter's one line. A charter that cannot be read gives
/// an empty line.
pub(crate) fn role_lines(
    config: &crate::config::Config,
    names: &std::collections::BTreeMap<String, String>,
) -> Vec<RoleLine> {
    let unbudgeted = config.unbudgeted_roles();
    config
        .role_names()
        .into_iter()
        .map(|name| {
            let charter = config
                .role(name)
                .charter
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty() && !line.starts_with('#'))
                        .map(|line| cut(line, CHARTER_LINE_MAX))
                })
                .unwrap_or_default();
            RoleLine {
                name: name.to_string(),
                display: names.get(name).cloned().unwrap_or_default(),
                charter,
                budget: !unbudgeted.iter().any(|role| role == name),
            }
        })
        .collect()
}

/// The note a `post` subject names, when it is one the owner started for
/// triage and `name` is the role it went to (console-api.md ticket 16).
pub(super) fn triage_note(
    store: &Store,
    name: &str,
    subject: Subject,
) -> Result<Option<Post>, BriefError> {
    if subject.kind != SubjectKind::Post {
        return Ok(None);
    }
    let id = subject.id.unwrap_or_default();
    let post = store.post(id)?;
    Ok(
        (post.addressee == name && post.ticket.is_none() && store.is_triage_note(id)?)
            .then_some(post),
    )
}

/// The subject of a triage brief: the note, the returning block, what
/// `briefs/triage.md` says, then the lists to triage against. The
/// instructions and the roles' lines are never cut or left out: a role
/// cannot be tagged or copied in right without its charter and budget, so
/// the roles' charters shrink to fit their share, and a budget that cannot
/// hold the instructions or the bare lines is an error. The other lists
/// name every entry when it fits; omit quiet threads and then old finished
/// channels when their one-line forms exceed the budget.
#[allow(clippy::too_many_arguments)] // each is one input of the subject, read by the caller
pub(super) fn triage_subject(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    note: &Post,
    triage: &Triage,
    carried: Option<i64>,
    owners: &Owners,
) -> Result<Part, BriefError> {
    let budget = role.subject_max_bytes;
    let earlier = store.earlier_activations(name, Some(&subject.to_string()), None)?;
    let since = earlier.first().map(|activation| activation.ended_at);
    let head = heading("Subject");
    let instructions = format!("### Triage\n\n{}\n\n", triage.text.trim_end());
    if head.len() + instructions.len() > budget / 2 {
        return Err(BriefError::TriageText {
            size: instructions.len(),
            max: budget,
        });
    }
    let rest = budget - head.len() - instructions.len();
    let each = rest / 8;
    let mut text = head;
    text += &cut_entry(&post_entry(note, since, owners), each);
    text += &cut_entry(&returning(&earlier, carried), each);
    text += &instructions;
    let roles = role_entries(&triage.roles, rest / 2)?;
    let (mut groups, mut omitted_threads) = triage_lines(store, note)?;
    let shortened_notice = |n: usize| match n {
        0 => String::new(),
        n => format!(
            "{n} entries shortened to fit; `yard read --open-topics --work <slug>` lists a piece \
             of work's threads\n"
        ),
    };
    let total: usize = groups.iter().map(|group| group.entries.len()).sum();
    let headings: usize = groups.iter().map(|group| group.heading.len()).sum();
    let roles_len: usize = roles.iter().map(String::len).sum();
    let omitted_notice = |threads: usize, finished: usize| {
        let mut notice = String::new();
        if threads > 0 {
            notice += &format!(
                "{threads} open threads left out; search with `yard search --kind post <words>`\n"
            );
        }
        if finished > 0 {
            notice += &format!("{finished} finished channels left out\n");
        }
        notice
    };
    let thread_group = groups.len() - 1;
    let finished_group = groups.iter().position(|group| {
        group
            .heading
            .starts_with("\n### Finished in the last 30 days")
    });
    let mut omitted_finished = 0;
    let (room, lines) = loop {
        let room = budget.saturating_sub(
            text.len()
                + 1
                + roles_len
                + headings
                + shortened_notice(total).len()
                + omitted_notice(omitted_threads, omitted_finished).len(),
        );
        let lines: usize = groups
            .iter()
            .flat_map(|group| &group.entries)
            .map(|entry| entry.short.len())
            .sum();
        if lines <= room {
            break (room, lines);
        }
        if !groups[thread_group].entries.is_empty() {
            groups[thread_group].entries.remove(0);
            omitted_threads += 1;
        } else if let Some(index) =
            finished_group.filter(|&index| !groups[index].entries.is_empty())
        {
            groups[index].entries.pop();
            omitted_finished += 1;
        } else {
            return Err(BriefError::TriageLists {
                size: lines,
                max: room,
            });
        }
    };
    let mut used = lines;
    let mut shortened = 0;
    let mut shown: Vec<Vec<bool>> = Vec::new();
    for group in &groups {
        let mut forms = Vec::new();
        for entry in &group.entries {
            let more = entry.full.len() - entry.short.len();
            let whole = more == 0 || used + more <= room;
            if more > 0 {
                match whole {
                    true => used += more,
                    false => shortened += 1,
                }
            }
            forms.push(whole);
        }
        shown.push(forms);
    }
    for (group, forms) in groups.iter().zip(&shown) {
        text += &group.heading;
        for (entry, whole) in group.entries.iter().zip(forms) {
            text += match whole {
                true => &entry.full,
                false => &entry.short,
            };
        }
    }
    text += &omitted_notice(omitted_threads, omitted_finished);
    text += &shortened_notice(shortened);
    roles.iter().for_each(|line| text.push_str(line));
    text.push('\n');
    Ok(Part {
        name: "Subject",
        text,
        budget,
    })
}

/// One line of a triage list: whole, and shortened for when the room is
/// short.
struct TriageEntry {
    full: String,
    short: String,
}

impl TriageEntry {
    fn same(line: String) -> Self {
        Self {
            short: line.clone(),
            full: line,
        }
    }
}

/// A triage list: its heading, then its entries. With no entries the
/// heading says so.
struct TriageGroup {
    heading: String,
    entries: Vec<TriageEntry>,
}

/// The roles' lines, each with its charter cut so that all fit in `room`
/// bytes. An error when the bare lines do not.
pub(super) fn role_entries(roles: &[RoleLine], room: usize) -> Result<Vec<String>, BriefError> {
    let heading = "\n### Roles\n";
    let bare: Vec<String> = roles
        .iter()
        .map(|role| {
            let shown = match role.display.is_empty() {
                true => String::new(),
                false => format!(" ({})", role.display),
            };
            let budget = match role.budget {
                true => "",
                false => " (no daily budget: ask the owner to tag it)",
            };
            format!("- {}{shown}{budget}:", role.name)
        })
        .collect();
    // A line is its bare text, a space, the charter and a newline.
    let size = heading.len() + bare.iter().map(|line| line.len() + 2).sum::<usize>();
    if size > room {
        return Err(BriefError::TriageRoles { size, max: room });
    }
    let share = (room - size) / roles.len().max(1);
    let mut lines = vec![heading.to_string()];
    for (role, bare) in roles.iter().zip(&bare) {
        let charter = match role.charter.len() <= share {
            true => role.charter.clone(),
            false if share < ENTRY_MIN => String::new(),
            false => cut(&role.charter, share),
        };
        lines.push(format!("{bare} {charter}\n"));
    }
    Ok(lines)
}

/// The lists a triage brief places the note against: current pieces of
/// work in full, streams with keeper and key rule, pieces finished in the
/// last 30 days by name and scope, and the owner's other open threads
/// (D-125-1).
fn triage_lines(store: &Store, note: &Post) -> Result<(Vec<TriageGroup>, usize), BriefError> {
    let facts = store.triage_facts(note.id)?;
    let mut groups = Vec::new();
    let mut works = TriageGroup {
        heading: match facts.works.is_empty() {
            true => "### Pieces of work\n\nNone open.\n".to_string(),
            false => "### Pieces of work\n".to_string(),
        },
        entries: Vec::new(),
    };
    for current in &facts.works {
        let work = &current.work;
        let tickets = match current.tickets.is_empty() {
            true => "none".to_string(),
            false => current
                .tickets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        };
        let short = format!("- `{}`: {}. Scope: {}.\n", work.slug, work.name, work.scope);
        let mut full = format!(
            "- `{}`: {}. Scope: {}. Tickets: {tickets}.\n",
            work.slug, work.name, work.scope
        );
        for headline in &current.headlines {
            full += &format!("  - {headline}\n");
        }
        works.entries.push(TriageEntry { full, short });
    }
    groups.push(works);
    if !facts.streams.is_empty() {
        groups.push(TriageGroup {
            heading: "\n### Streams\n\nOne open thread per key: a root posted with \
                      `--work <slug> --key <text>` is refused while the stream holds one with \
                      that key.\n"
                .to_string(),
            entries: facts
                .streams
                .iter()
                .map(|stream| {
                    TriageEntry::same(format!(
                        "- `{}`: {}. Scope: {}. Keeper: {}.\n",
                        stream.slug,
                        stream.name,
                        stream.scope,
                        stream.keeper.as_deref().unwrap_or("-")
                    ))
                })
                .collect(),
        });
    }
    if !facts.finished.is_empty() {
        groups.push(TriageGroup {
            heading: "\n### Finished in the last 30 days\n".to_string(),
            entries: facts
                .finished
                .iter()
                .map(|work| {
                    TriageEntry::same(format!(
                        "- `{}`: {}. Scope: {}.\n",
                        work.slug, work.name, work.scope
                    ))
                })
                .collect(),
        });
    }
    let mut threads = TriageGroup {
        heading: match facts.threads.is_empty() {
            true => "\n### The owner's other open threads\n\nNone.\n".to_string(),
            false => "\n### The owner's other open threads\n".to_string(),
        },
        entries: Vec::new(),
    };
    for topic in &facts.threads {
        let root = &topic.root;
        let title = root.headline();
        let place = match store.work_of(root.id)? {
            Some(work) => format!("in `{}`", work.slug),
            None if store.is_placed(root.id)? => "in General".to_string(),
            None => "not placed".to_string(),
        };
        let line = |max| format!("- P-{} ({place}): {}\n", root.id, cut(&title, max));
        threads.entries.push(TriageEntry {
            full: line(TITLE_LINE_MAX),
            short: line(SHORT_TITLE_MAX),
        });
    }
    groups.push(threads);
    Ok((groups, facts.older_threads))
}

/// The ask of a triage brief.
pub(super) fn triage_ask(subject: Subject, kept: &str) -> Part {
    let id = subject.id.unwrap_or_default();
    let body = format!(
        "Triage the owner's new thread P-{id}: place it, or when it repeats one of the owner's \
         other open threads, reply in this thread saying which; tag who should answer in one \
         line; do not answer for them. Stop once you have posted."
    );
    // The posts of these subjects reach a running session
    // (`docs/design/harness.md` section 2, "How it arrives").
    let body = match subject.kind {
        SubjectKind::Topic | SubjectKind::Post | SubjectKind::Park => {
            format!("{body}\n\n{}", crate::sends::HOW_IT_ARRIVES_ACTIVATION)
        }
        _ => body,
    };
    let body = match kept {
        "" => body,
        kept => format!("{body}\n\n{kept}"),
    };
    let mut part = whole("The ask", &body, ASK_MAX_BYTES);
    part.text = format!("{}\n", part.text.trim_end());
    part
}
