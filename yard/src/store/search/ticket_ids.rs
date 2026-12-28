//! The printed form `'t-N'` of a ticket id in a `yard query`: where it is
//! compared with a ticket-id column (`=`, `==`, `!=`, `<>`, `IN`), it is
//! rewritten to read as `N`. Every other `'t-N'` is left as written.
//!
//! Where the column's table is not certain (a CTE, a subquery), the
//! rewrite picks by the value's type, so a text column still compares
//! with the text.
//!
//! Edit it for: Which comparisons take the printed ticket form.

use std::ops::Range;

/// The columns besides `tickets.id` that hold a ticket id.
const COLUMNS: &[&str] = &[
    "ticket",
    "ticket_id",
    "doc_ticket",
    "follow_up",
    "about_ticket",
    "wait_ticket",
];

/// The tables with both `ticket` and `ticket_id`, real or a query alias.
const BOTH_NAMES: &[&str] = &[
    "events",
    "posts",
    "decisions",
    "jobs",
    "reviews",
    "journal_own",
];

/// Words that follow a table in `FROM` and so are not its alias.
const NOT_ALIASES: &[&str] = &[
    "where",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "outer",
    "cross",
    "natural",
    "on",
    "using",
    "group",
    "order",
    "having",
    "limit",
    "window",
    "union",
    "intersect",
    "except",
    "indexed",
    "not",
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A bare or quoted name, a keyword or a number.
    Word,
    Text,
    Punct,
}

struct Token {
    kind: Kind,
    /// A word without its quotes and in lower case; a string or
    /// punctuation as written.
    text: String,
    at: Range<usize>,
}

impl Token {
    fn is(&self, text: &str) -> bool {
        self.kind != Kind::Text && self.text == text
    }
}

fn tokens(sql: &str) -> Vec<Token> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let (start, c) = (at, bytes[at]);
        let rest = &sql[at..];
        let past = |end: &str, from: usize| {
            rest[from..]
                .find(end)
                .map_or(sql.len(), |i| start + from + i + end.len())
        };
        let kind = if c.is_ascii_whitespace() {
            at += 1;
            continue;
        } else if rest.starts_with("--") {
            at = past("\n", 2);
            continue;
        } else if rest.starts_with("/*") {
            at = past("*/", 2);
            continue;
        } else if matches!(c, b'\'' | b'"' | b'`' | b'[') {
            let close = if c == b'[' { b']' } else { c };
            at += 1;
            while at < bytes.len() {
                if bytes[at] != close {
                    at += 1;
                } else if close != b']' && bytes.get(at + 1) == Some(&close) {
                    at += 2;
                } else {
                    at += 1;
                    break;
                }
            }
            if c == b'\'' { Kind::Text } else { Kind::Word }
        } else if c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii() {
            while at < bytes.len()
                && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_' || !bytes[at].is_ascii())
            {
                at += 1;
            }
            Kind::Word
        } else {
            let two = ["==", "!=", "<>", "<=", ">=", "||", "->", "<<", ">>"];
            at += if two.iter().any(|op| rest.starts_with(op)) {
                2
            } else {
                1
            };
            Kind::Punct
        };
        let written = &sql[start..at];
        let text = match kind {
            Kind::Word => written
                .trim_matches(['"', '`', '[', ']'])
                .to_ascii_lowercase(),
            _ => written.to_string(),
        };
        out.push(Token {
            kind,
            text,
            at: start..at,
        });
    }
    out
}

/// What a name in `FROM` reads.
enum Source {
    Table(String),
    /// A subquery or CTE, by the scope of its body.
    Query(usize),
}

/// A statement, or the inside of one pair of parentheses; each side of a
/// `UNION` is one of its own.
#[derive(Default)]
struct Scope {
    parent: Option<usize>,
    sources: Vec<(String, Source)>,
}

struct Parsed {
    tokens: Vec<Token>,
    scopes: Vec<Scope>,
    /// The scope each token is in.
    scope_of: Vec<usize>,
}

fn parse(sql: &str) -> Parsed {
    let tokens = tokens(sql);
    let mut scopes = vec![Scope::default()];
    let mut scope_of = Vec::with_capacity(tokens.len());
    // Each open parenthesis: its index and the scope outside it.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut closes = vec![None; tokens.len()];
    let mut inside = vec![0; tokens.len()];
    let mut current = 0;
    for (i, token) in tokens.iter().enumerate() {
        if token.is(")")
            && let Some((from, outside)) = open.pop()
        {
            closes[from] = Some(i);
            current = outside;
        }
        if token.is("union") || token.is("intersect") || token.is("except") {
            scopes.push(Scope {
                parent: scopes[current].parent,
                sources: Vec::new(),
            });
            current = scopes.len() - 1;
        }
        scope_of.push(current);
        if token.is("(") {
            open.push((i, current));
            scopes.push(Scope {
                parent: Some(current),
                sources: Vec::new(),
            });
            current = scopes.len() - 1;
            inside[i] = current;
        }
    }

    // `name [(columns)] AS [[NOT] MATERIALIZED] (`
    let mut ctes: Vec<(&str, usize)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if !token.is("as") || i == 0 {
            continue;
        }
        let mut body = i + 1;
        while tokens
            .get(body)
            .is_some_and(|t| t.is("not") || t.is("materialized"))
        {
            body += 1;
        }
        if !tokens.get(body).is_some_and(|t| t.is("(")) {
            continue;
        }
        let mut name = i - 1;
        if tokens[name].is(")") {
            match closes.iter().position(|close| *close == Some(name)) {
                Some(from) if from > 0 => name = from - 1,
                _ => continue,
            }
        }
        ctes.push((&tokens[name].text, inside[body]));
    }

    let word = |i: usize| tokens.get(i).filter(|t| t.kind == Kind::Word);
    let mut found: Vec<(usize, String, Source)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if !(token.is("from") || token.is("join")) {
            continue;
        }
        let mut at = i + 1;
        loop {
            let (mut name, source) = if tokens.get(at).is_some_and(|t| t.is("(")) {
                let body = inside[at];
                let Some(close) = closes[at] else { break };
                at = close + 1;
                (String::new(), Source::Query(body))
            } else {
                let Some(mut table) = word(at) else { break };
                if tokens.get(at + 1).is_some_and(|t| t.is(".")) {
                    let Some(after) = word(at + 2) else { break };
                    table = after;
                    at += 2;
                }
                at += 1;
                let source = match ctes.iter().find(|(name, _)| *name == table.text) {
                    Some((_, body)) => Source::Query(*body),
                    None => Source::Table(table.text.clone()),
                };
                (table.text.clone(), source)
            };
            if tokens.get(at).is_some_and(|t| t.is("as")) {
                at += 1;
            }
            if let Some(alias) = word(at).filter(|t| !NOT_ALIASES.contains(&t.text.as_str())) {
                name = alias.text.clone();
                at += 1;
            }
            found.push((scope_of[i], name, source));
            if !tokens.get(at).is_some_and(|t| t.is(",")) {
                break;
            }
            at += 1;
        }
    }
    for (scope, name, source) in found {
        scopes[scope].sources.push((name, source));
    }
    Parsed {
        tokens,
        scopes,
        scope_of,
    }
}

impl Parsed {
    /// The sources `column` may come from: the one `qualifier` names, or
    /// every one of the nearest scope that reads any.
    fn sources(&self, mut scope: usize, qualifier: Option<&str>) -> Vec<&Source> {
        loop {
            let found: Vec<&Source> = self.scopes[scope]
                .sources
                .iter()
                .filter(|(name, _)| qualifier.is_none_or(|q| q == name))
                .map(|(_, source)| source)
                .collect();
            match self.scopes[scope].parent {
                Some(parent) if found.is_empty() => scope = parent,
                _ => return found,
            }
        }
    }

    /// Whether `source` is `tickets`, or a query that reads it.
    fn reads_tickets(&self, source: &Source, depth: usize) -> bool {
        match source {
            Source::Table(table) => table == "tickets",
            Source::Query(body) => {
                depth < 8
                    && self.scopes[*body]
                        .sources
                        .iter()
                        .any(|(_, inner)| self.reads_tickets(inner, depth + 1))
            }
        }
    }

    /// What the literal at `literal` reads as when compared with the column
    /// whose name is the token at `column`; None when that column holds no
    /// ticket id.
    fn read_as(&self, sql: &str, column: usize, literal: usize) -> Option<String> {
        let written = &self.tokens[literal].text;
        let number = written.strip_prefix("'t-")?.strip_suffix('\'')?;
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = self.tokens[column].text.as_str();
        let qualified = column >= 2 && self.tokens[column - 1].is(".");
        let qualifier = qualified.then(|| self.tokens[column - 2].text.as_str());
        let sources = self.sources(self.scope_of[column], qualifier);
        let all = |tables: &[&str]| {
            !sources.is_empty()
                && sources.iter().all(
                    |source| matches!(source, Source::Table(t) if tables.contains(&t.as_str())),
                )
        };
        let certain = match name {
            "id" if all(&["tickets"]) => true,
            "id" if sources.iter().any(|s| self.reads_tickets(s, 0)) => false,
            "ticket" | "ticket_id" => all(BOTH_NAMES),
            _ if COLUMNS.contains(&name) => false,
            _ => return None,
        };
        if certain {
            return Some(number.to_string());
        }
        // The column with its qualifiers, as written.
        let mut from = column;
        while from >= 2 && self.tokens[from - 1].is(".") {
            from -= 2;
        }
        let column = &sql[self.tokens[from].at.start..self.tokens[column].at.end];
        Some(format!(
            "(CASE typeof({column}) WHEN 'integer' THEN {number} ELSE {written} END)"
        ))
    }
}

/// `sql` with each `'t-N'` compared with a ticket-id column read as `N`.
pub(super) fn numbered(sql: &str) -> String {
    let parsed = parse(sql);
    let tokens = &parsed.tokens;
    let is = |i: usize, text: &str| tokens.get(i).is_some_and(|t| t.is(text));
    let mut edits: Vec<(usize, String)> = Vec::new();
    let mut edit = |column: usize, literal: usize| {
        // A literal that is part of a longer expression is left alone.
        if !is(literal + 1, "||")
            && let Some(as_read) = parsed.read_as(sql, column, literal)
        {
            edits.push((literal, as_read));
        }
    };
    for (i, token) in tokens.iter().enumerate() {
        if ["=", "==", "!=", "<>"].iter().any(|op| token.is(op)) && i > 0 {
            if tokens[i - 1].kind == Kind::Word && tokens.get(i + 1).is_some() {
                edit(i - 1, i + 1);
            } else if tokens[i - 1].kind == Kind::Text {
                // `'t-N' = [[schema.]table.]column`
                let mut column = i + 1;
                while is(column + 1, ".") {
                    column += 2;
                }
                if tokens.get(column).is_some_and(|t| t.kind == Kind::Word) && !is(column + 1, "(")
                {
                    edit(column, i - 1);
                }
            }
        } else if token.is("in") && i > 0 && is(i + 1, "(") {
            let column = if is(i - 1, "not") {
                i.checked_sub(2)
            } else {
                Some(i - 1)
            };
            let Some(column) = column.filter(|c| tokens[*c].kind == Kind::Word) else {
                continue;
            };
            let mut depth = 0;
            for (at, inner) in tokens.iter().enumerate().skip(i + 1) {
                if is(at, "(") {
                    depth += 1;
                } else if is(at, ")") {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if depth == 1
                    && inner.kind == Kind::Text
                    && (is(at - 1, "(") || is(at - 1, ","))
                {
                    edit(column, at);
                }
            }
        }
    }
    edits.sort_by_key(|(literal, _)| *literal);
    let mut out = sql.to_string();
    for (literal, as_read) in edits.into_iter().rev() {
        // Spaces keep the number apart from a keyword written against it.
        out.replace_range(tokens[literal].at.clone(), &format!(" {as_read} "));
    }
    out
}
