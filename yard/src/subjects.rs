//! A repo's PR title and squash commit subject (repos.md section 2,
//! D-655-1): `[repos."<owner>/<name>"] pr_title` and `commit_message`,
//! one-line templates over the ticket's `{id}`, `{title}` and `{issue}`.

use crate::types::{IssueNumber, TicketId};

/// The placeholders a subject template may hold.
pub(crate) const PLACEHOLDERS: [&str; 3] = ["id", "title", "issue"];

/// The default `pr_title`: the ticket's title, as yard wrote it before the
/// key.
#[cfg(test)]
pub(crate) const DEFAULT_PR_TITLE: &str = "{title}";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    Id,
    Title,
    Issue,
}

/// A parsed `pr_title` or `commit_message`. A placeholder is `{name}`,
/// `name` of letters, digits and `_`, as in `pr.md`; any other `{` is text.
/// An unknown name is refused, so a bad key fails the config load.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Subject {
    pieces: Vec<Piece>,
}

impl Default for Subject {
    fn default() -> Subject {
        // DEFAULT_PR_TITLE, `{title}`, built directly; a test pins the two
        // equal.
        Subject {
            pieces: vec![Piece::Title],
        }
    }
}

impl TryFrom<String> for Subject {
    type Error = String;

    fn try_from(text: String) -> Result<Subject, String> {
        Subject::parse(&text)
    }
}

/// The template as the config wrote it.
impl std::fmt::Display for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.pieces.iter().try_for_each(|piece| match piece {
            Piece::Text(literal) => f.write_str(literal),
            Piece::Id => f.write_str("{id}"),
            Piece::Title => f.write_str("{title}"),
            Piece::Issue => f.write_str("{issue}"),
        })
    }
}

/// A repo's two subject templates, as the conductor reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subjects {
    /// `pr_title`. Default: `{title}`.
    pub pr_title: Subject,
    /// `commit_message`, the squash commit's whole subject.
    /// `None`: `<PR title> (#N)`.
    pub commit_message: Option<Subject>,
}

impl Subjects {
    /// The repo's keys, or the defaults for a repo the config does not
    /// name.
    pub(crate) fn of(repo: Option<&crate::config::Repo>) -> Subjects {
        Subjects {
            pr_title: repo
                .and_then(|repo| repo.pr_title.clone())
                .unwrap_or_default(),
            commit_message: repo.and_then(|repo| repo.commit_message.clone()),
        }
    }
}

/// What a template needs that the ticket does not have: `{issue}` on a
/// ticket with no linked issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoIssue;

impl Subject {
    pub fn parse(text: &str) -> Result<Subject, String> {
        let mut pieces = Vec::new();
        let mut literal = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('{') {
            literal.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let name_len = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            let name = &after[..name_len];
            if name.is_empty() || !after[name_len..].starts_with('}') {
                literal.push('{');
                rest = after;
                continue;
            }
            let piece = match name {
                "id" => Piece::Id,
                "title" => Piece::Title,
                "issue" => Piece::Issue,
                _ => {
                    return Err(format!(
                        "unknown placeholder {{{name}}}: the known ones are {}",
                        PLACEHOLDERS.map(|known| format!("{{{known}}}")).join(", ")
                    ));
                }
            };
            if !literal.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut literal)));
            }
            pieces.push(piece);
            rest = &after[name_len + 1..];
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            pieces.push(Piece::Text(literal));
        }
        Ok(Subject { pieces })
    }

    /// The template filled for a ticket, as one line of at most `max`
    /// characters (see [`one_line`]). `{issue}` is the bare number; a
    /// template holding it on a ticket with no issue is [`NoIssue`], never
    /// an empty expansion.
    pub(crate) fn render(
        &self,
        id: TicketId,
        title: &str,
        issue: Option<IssueNumber>,
        max: usize,
    ) -> Result<String, NoIssue> {
        let mut text = String::new();
        for piece in &self.pieces {
            match piece {
                Piece::Text(literal) => text.push_str(literal),
                Piece::Id => text.push_str(&id.to_string()),
                Piece::Title => text.push_str(title),
                Piece::Issue => text.push_str(&issue.ok_or(NoIssue)?.to_string()),
            }
        }
        Ok(one_line(&text, max))
    }
}

/// `text` as one line: each run of whitespace, newlines included, one
/// space, trimmed; when longer than `max` characters, its first words, cut
/// before the word that would pass `max - 1` and ended with `…`, a first
/// word that alone passes `max - 1` cut inside. Empty for text with no
/// words.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let whole = words.join(" ");
    if whole.chars().count() <= max {
        return whole;
    }
    let keep = max.saturating_sub(1).max(1);
    let mut line = String::new();
    for word in &words {
        let next = match line.is_empty() {
            true => word.chars().count(),
            false => line.chars().count() + 1 + word.chars().count(),
        };
        if next > keep {
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if line.is_empty() {
        line = words[0].chars().take(keep).collect();
    }
    line.push('…');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: TicketId = TicketId(655);

    #[test]
    fn the_default_is_the_tickets_title() {
        let title = "Set the PR title";
        assert_eq!(
            Subject::default().render(ID, title, None, 80).unwrap(),
            title
        );
        assert_eq!(
            Subject::default(),
            Subject::parse(DEFAULT_PR_TITLE).unwrap()
        );
    }

    #[test]
    fn a_custom_format_fills_each_placeholder() {
        let subject = Subject::parse("feat(PROJ-{issue}): {title} [{id}]").unwrap();
        assert_eq!(
            subject
                .render(ID, "Add widgets", Some(IssueNumber(42)), 80)
                .unwrap(),
            "feat(PROJ-42): Add widgets [t-655]"
        );
        let hashed = Subject::parse("{title} (#{issue})").unwrap();
        assert_eq!(
            hashed.render(ID, "Fix", Some(IssueNumber(7)), 80).unwrap(),
            "Fix (#7)"
        );
    }

    #[test]
    fn an_unknown_placeholder_is_refused_and_a_stray_brace_is_text() {
        let error = Subject::parse("{ticket}: {title}").unwrap_err();
        assert!(error.contains("unknown placeholder {ticket}"), "{error}");
        assert!(error.contains("{id}, {title}, {issue}"), "{error}");
        let stray = Subject::parse("{ {title} {}").unwrap();
        assert_eq!(stray.render(ID, "x", None, 80).unwrap(), "{ x {}");
    }

    #[test]
    fn issue_on_a_ticket_with_none_is_refused_not_left_empty() {
        let subject = Subject::parse("#{issue} {title}").unwrap();
        assert_eq!(subject.render(ID, "x", None, 80), Err(NoIssue));
        // A template without `{issue}` needs none.
        assert!(
            Subject::parse("{id}")
                .unwrap()
                .render(ID, "x", None, 80)
                .is_ok()
        );
    }

    #[test]
    fn the_result_is_one_trimmed_line_cut_at_the_limit() {
        let subject = Subject::parse("  {id}:\n\t{title}  ").unwrap();
        assert_eq!(
            subject.render(ID, "two\n\nlines", None, 80).unwrap(),
            "t-655: two lines"
        );
        assert_eq!(
            subject.render(ID, "alpha beta gamma", None, 16).unwrap(),
            "t-655: alpha…"
        );
        assert_eq!(one_line("abcdefghij", 5), "abcd…");
    }
}
