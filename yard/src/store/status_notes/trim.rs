//! The status note's facts pack as sections of lines, and what is left out
//! of it to fit its byte limit (`docs/design/roles.md`, section 3).
//!
//! Edit it for: how the pack is rendered, and the order in which its lines
//! are cut.

/// When a line may be left out, in the order the kinds are cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// What the owner is owed: never cut.
    Owed,
    /// A merged ticket without `visible`.
    Merged,
    /// A journal line of the role.
    Journal,
    /// Another action of the role.
    Action,
    /// A merged `visible` ticket.
    Visible,
    /// A line of any other section.
    Other,
}

/// What a section's reasons explain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Why {
    #[default]
    None,
    Rounds,
    Repeats,
}

#[derive(Debug, Clone)]
pub(super) struct Reason {
    /// Orders reasons for the cut: the oldest goes first.
    pub(crate) at: (i64, i64),
    pub(crate) text: String,
}

#[derive(Debug, Clone)]
pub(super) struct Line {
    pub(crate) kind: Kind,
    /// Orders lines for the cut: the oldest goes first.
    pub(crate) at: (i64, i64),
    pub(crate) text: String,
    /// Indented under the line, each left out on its own.
    pub(crate) reasons: Vec<Reason>,
}

impl Line {
    pub(crate) fn new(kind: Kind, text: String) -> Line {
        Line {
            kind,
            at: (0, 0),
            text,
            reasons: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Section {
    title: String,
    why: Why,
    lines: Vec<Line>,
    /// Lines left out, by kind.
    cut: Vec<(Kind, usize)>,
    reasons_cut: usize,
}

impl Section {
    pub(crate) fn new(title: impl Into<String>, why: Why, lines: Vec<Line>) -> Section {
        Section {
            title: title.into(),
            why,
            lines,
            cut: Vec::new(),
            reasons_cut: 0,
        }
    }

    /// A section of lines that are only cut as other sections' are.
    pub(crate) fn plain(title: impl Into<String>, lines: Vec<String>) -> Section {
        let lines = lines
            .into_iter()
            .map(|text| Line::new(Kind::Other, text))
            .collect();
        Section::new(title, Why::None, lines)
    }

    /// Hand each piece of the section's text to `out`, so its length and its
    /// rendering cannot differ.
    fn write(&self, out: &mut impl FnMut(&str)) {
        out("### ");
        out(&self.title);
        out("\n\n");
        for line in &self.lines {
            out(&line.text);
            out("\n");
            for reason in &line.reasons {
                out("  - ");
                out(&reason.text);
                out("\n");
            }
        }
        for (kind, n) in &self.cut {
            let what = match kind {
                Kind::Merged => "merged tickets without `visible`",
                Kind::Journal => "journal lines",
                Kind::Action => "other actions of the role",
                Kind::Visible => "`visible` merged tickets",
                Kind::Owed | Kind::Other => "lines",
            };
            out(&format!("- {n} {what} left out.\n"));
        }
        if self.reasons_cut > 0 {
            let of = match self.why {
                Why::Repeats => "repeats",
                _ => "failed rounds",
            };
            out(&format!(
                "- {} reasons of {of} left out.\n",
                self.reasons_cut
            ));
        }
        if self.lines.is_empty() && self.cut.is_empty() {
            out("None.\n");
        }
        out("\n");
    }

    fn drop_line(&mut self, index: usize) {
        let kind = self.lines.remove(index).kind;
        match self.cut.iter_mut().find(|(cut, _)| *cut == kind) {
            Some((_, n)) => *n += 1,
            None => self.cut.push((kind, 1)),
        }
    }

    /// The bytes of the lines that may still be cut as [`Kind::Other`].
    fn other_bytes(&self) -> usize {
        self.lines
            .iter()
            .filter(|line| line.kind == Kind::Other)
            .map(|line| line.text.len() + 1)
            .sum()
    }
}

/// Leave out the oldest line of `kind`, if any section holds one.
fn drop_oldest(sections: &mut [Section], kind: Kind) -> bool {
    let oldest = sections
        .iter()
        .enumerate()
        .flat_map(|(s, section)| {
            section
                .lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line.kind == kind)
                .map(move |(l, line)| (line.at, s, l))
        })
        .min();
    let Some((_, s, l)) = oldest else {
        return false;
    };
    sections[s].drop_line(l);
    true
}

/// Leave out the oldest reason of the sections explaining `why`.
fn drop_reason(sections: &mut [Section], why: Why) -> bool {
    let oldest = sections
        .iter()
        .enumerate()
        .filter(|(_, section)| section.why == why)
        .flat_map(|(s, section)| {
            section.lines.iter().enumerate().flat_map(move |(l, line)| {
                line.reasons
                    .iter()
                    .enumerate()
                    .map(move |(r, reason)| (reason.at, s, l, r))
            })
        })
        .min();
    let Some((_, s, l, r)) = oldest else {
        return false;
    };
    sections[s].lines[l].reasons.remove(r);
    sections[s].reasons_cut += 1;
    true
}

/// Leave out the last line of the longest of the other sections.
fn drop_longest(sections: &mut [Section]) -> bool {
    let Some(section) = sections
        .iter_mut()
        .filter(|section| section.other_bytes() > 0)
        .max_by_key(|section| section.other_bytes())
    else {
        return false;
    };
    match section
        .lines
        .iter()
        .rposition(|line| line.kind == Kind::Other)
    {
        Some(last) => {
            section.drop_line(last);
            true
        }
        None => false,
    }
}

fn length(head: &str, sections: &[Section]) -> usize {
    let mut length = head.len();
    for section in sections {
        section.write(&mut |piece| length += piece.len());
    }
    length
}

/// `head` then the sections, within `limit` bytes. Lines are left out in the
/// order roles.md gives, each kind only as far as needed; when what the
/// owner is owed and the headings alone pass `limit`, the text goes over.
pub(super) fn fit(head: &str, mut sections: Vec<Section>, limit: usize) -> String {
    while length(head, &sections) > limit {
        let s = &mut sections;
        let dropped = drop_oldest(s, Kind::Merged)
            || drop_oldest(s, Kind::Journal)
            || drop_oldest(s, Kind::Action)
            || drop_reason(s, Why::Rounds)
            || drop_reason(s, Why::Repeats)
            || drop_oldest(s, Kind::Visible)
            || drop_longest(s);
        if !dropped {
            break;
        }
    }
    let mut out = head.to_string();
    for section in &sections {
        section.write(&mut |piece| out.push_str(piece));
    }
    out
}
