//! The printed form `'t-N'` of a ticket id in a `yard query`: where it is
//! compared with a ticket-id column (`=`, `==`, `!=`, `<>`, `IN`), it is
//! rewritten to read as `N`. Every other `'t-N'` is left as written.
//!
//! A column of a CTE or subquery is followed to the column it selects. One
//! that selects anything else (a JSON value, an expression, a `key`) is no
//! ticket id. One that is a ticket id on only some sides of a compound is
//! refused, naming `N`.
//!
//! Edit it for: Which comparisons take the printed ticket form.

use std::ops::Range;

use super::QUERY_ALIASES;

/// The columns besides `tickets.id` that hold a ticket id.
const COLUMNS: &[&str] = &[
    "ticket",
    "ticket_id",
    "doc_ticket",
    "follow_up",
    "about_ticket",
    "wait_ticket",
];

/// Words a parenthesis may follow without being a function's.
const BEFORE_PAREN: &[&str] = &[
    "select", "distinct", "all", "where", "and", "or", "not", "on", "when", "then", "else", "case",
    "having", "by",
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
    /// A subquery or CTE: the scope of its body, and the column names a CTE
    /// lists for itself.
    Query(usize, Vec<String>),
}

/// A statement, or the inside of one pair of parentheses; each side of a
/// compound (`UNION`) is one of its own.
#[derive(Default)]
struct Scope {
    parent: Option<usize>,
    /// The next side of a compound.
    next: Option<usize>,
    sources: Vec<(String, Source)>,
}

/// What a column holds.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    TicketId,
    Other,
    /// A ticket id on some sides of a compound only.
    Both,
}

fn combined(found: impl IntoIterator<Item = Holds>) -> Option<Holds> {
    found
        .into_iter()
        .reduce(|a, b| if a == b { a } else { Holds::Both })
}

struct Parsed {
    aliases: bool,
    tokens: Vec<Token>,
    scopes: Vec<Scope>,
    /// The scope each token is in.
    scope_of: Vec<usize>,
    /// For each `(`, its `)`.
    closes: Vec<Option<usize>>,
}

fn parse(sql: &str, aliases: bool) -> Parsed {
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
                ..Scope::default()
            });
            let side = scopes.len() - 1;
            scopes[current].next = Some(side);
            current = side;
        }
        scope_of.push(current);
        if token.is("(") {
            open.push((i, current));
            scopes.push(Scope {
                parent: Some(current),
                ..Scope::default()
            });
            current = scopes.len() - 1;
            inside[i] = current;
        }
    }

    // `name [(columns)] AS [[NOT] MATERIALIZED] (`
    let mut ctes: Vec<(&str, usize, Vec<String>)> = Vec::new();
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
        let mut columns = Vec::new();
        if tokens[name].is(")") {
            match closes.iter().position(|close| *close == Some(name)) {
                Some(from) if from > 0 => {
                    columns = tokens[from + 1..name]
                        .iter()
                        .filter(|t| t.kind == Kind::Word)
                        .map(|t| t.text.clone())
                        .collect();
                    name = from - 1;
                }
                _ => continue,
            }
        }
        ctes.push((&tokens[name].text, inside[body], columns));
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
                let Some(close) = closes[at] else { break };
                let mut inner = at + 1;
                let mut end = close;
                while tokens.get(inner).is_some_and(|t| t.is("(")) && closes[inner] == Some(end - 1)
                {
                    end -= 1;
                    inner += 1;
                }
                let source = if inner + 1 == end {
                    match word(inner) {
                        Some(table) => match ctes.iter().find(|(name, ..)| *name == table.text) {
                            Some((_, body, columns)) => Source::Query(*body, columns.clone()),
                            None => Source::Table(table.text.clone()),
                        },
                        None => Source::Query(inside[at], Vec::new()),
                    }
                } else {
                    // `inner` starts the SELECT in its own scope, even when
                    // more parentheses enclose it than the FROM requires.
                    Source::Query(scope_of[inner], Vec::new())
                };
                at = close + 1;
                let name = match &source {
                    Source::Table(table) => table.clone(),
                    Source::Query(..) => String::new(),
                };
                (name, source)
            } else {
                let Some(mut table) = word(at) else { break };
                if tokens.get(at + 1).is_some_and(|t| t.is(".")) {
                    let Some(after) = word(at + 2) else { break };
                    table = after;
                    at += 2;
                }
                at += 1;
                let source = match ctes.iter().find(|(name, ..)| *name == table.text) {
                    Some((_, body, columns)) => Source::Query(*body, columns.clone()),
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
        aliases,
        tokens,
        scopes,
        scope_of,
        closes,
    }
}

impl Parsed {
    fn is(&self, at: usize, text: &str) -> bool {
        self.tokens.get(at).is_some_and(|t| t.is(text))
    }

    /// `from..=to` without the parentheses that only wrap it.
    fn bare(&self, mut from: usize, mut to: usize) -> (usize, usize) {
        while from + 1 < to && self.is(from, "(") && self.closes[from] == Some(to) {
            from += 1;
            to -= 1;
        }
        (from, to)
    }

    /// The name of the column `from..=to` is, when it is `[[s.]t.]column`.
    fn column(&self, from: usize, to: usize) -> Option<usize> {
        let word = |at: usize| self.tokens[at].kind == Kind::Word;
        ((to - from).is_multiple_of(2)
            && (from..=to).all(|at| match (at - from) % 2 {
                0 => word(at),
                _ => self.is(at, "."),
            }))
        .then_some(to)
    }

    /// The operand that ends at `to`; None for a function's call.
    fn operand_before(&self, to: usize) -> Option<(usize, usize)> {
        let mut from = to;
        if self.is(to, ")") {
            from = self.closes.iter().position(|close| *close == Some(to))?;
            let called = from.checked_sub(1).is_some_and(|at| {
                let before = &self.tokens[at];
                before.kind == Kind::Word && !BEFORE_PAREN.contains(&before.text.as_str())
            });
            if called {
                return None;
            }
        } else {
            while from >= 2 && self.is(from - 1, ".") {
                from -= 2;
            }
        }
        Some(self.bare(from, to))
    }

    /// The operand that starts at `from`.
    fn operand_after(&self, from: usize) -> Option<(usize, usize)> {
        let mut to = from;
        if self.is(from, "(") {
            to = self.closes[from]?;
        } else {
            while self.is(to + 1, ".") {
                to += 2;
            }
            if to >= self.tokens.len() || self.is(to + 1, "(") {
                return None;
            }
        }
        Some(self.bare(from, to))
    }

    /// `from..=to` split at the commas of `scope`.
    fn items(&self, scope: usize, from: usize, to: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut start = from;
        for at in from..=to {
            if self.scope_of[at] == scope && self.is(at, ",") {
                out.extend((start < at).then(|| (start, at - 1)));
                start = at + 1;
            }
        }
        out.extend((start <= to).then_some((start, to)));
        out
    }

    /// The result columns of the `SELECT` in `scope`: the name each has and
    /// the tokens it selects.
    fn selected(&self, scope: usize) -> Vec<(Option<&str>, (usize, usize))> {
        let here = |at: &usize| self.scope_of[*at] == scope;
        let all = 0..self.tokens.len();
        let Some(select) = all.clone().find(|at| here(at) && self.is(*at, "select")) else {
            return Vec::new();
        };
        let mut from = select + 1;
        if self.is(from, "distinct") || self.is(from, "all") {
            from += 1;
        }
        let ends = ["from", "where", "group", "order", "limit", "window"];
        let end = (from..self.tokens.len())
            .find(|at| {
                // A token of an outer scope is past this one's parenthesis.
                let mut inner = Some(self.scope_of[*at]);
                while inner.is_some_and(|s| s != scope) {
                    inner = inner.and_then(|s| self.scopes[s].parent);
                }
                inner.is_none() || (here(at) && ends.iter().any(|word| self.is(*at, word)))
            })
            .unwrap_or(self.tokens.len());
        if from >= end {
            return Vec::new();
        }
        self.items(scope, from, end - 1)
            .into_iter()
            .map(|(a, b)| {
                let last = &self.tokens[b];
                if b >= a + 2 && self.is(b - 1, "as") {
                    return (Some(last.text.as_str()), (a, b - 2));
                }
                let implicit = b > a
                    && last.kind == Kind::Word
                    && !last.is("end")
                    && (self.tokens[b - 1].kind != Kind::Punct || self.is(b - 1, ")"));
                match implicit {
                    true => (Some(last.text.as_str()), (a, b - 1)),
                    false => (
                        self.column(a, b).map(|at| self.tokens[at].text.as_str()),
                        (a, b),
                    ),
                }
            })
            .collect()
    }

    /// What the column `from..=to` of `scope` holds; an expression is no
    /// ticket id.
    fn holds(&self, scope: usize, from: usize, to: usize, depth: usize) -> Option<Holds> {
        let (from, to) = self.bare(from, to);
        let Some(at) = self.column(from, to) else {
            return Some(Holds::Other);
        };
        let qualifier = (at >= from + 2).then(|| self.tokens[at - 2].text.as_str());
        self.resolve(scope, qualifier, &self.tokens[at].text, depth)
    }

    /// What the column `name` of a query's body holds; None when it has no
    /// such column.
    fn output(&self, body: usize, names: &[String], name: &str, depth: usize) -> Option<Holds> {
        if depth > 8 {
            return None;
        }
        let first = self.selected(body);
        let at = match names.is_empty() {
            true => first.iter().position(|(n, _)| *n == Some(name)),
            false => Some(names.iter().position(|n| n == name)?),
        };
        let sides = std::iter::successors(Some(body), |side| self.scopes[*side].next);
        match at {
            Some(at) => combined(sides.filter_map(|side| {
                let (_, (from, to)) = *self.selected(side).get(at)?;
                self.holds(side, from, to, depth + 1)
            })),
            // `*` or `t.*`
            None => combined(sides.filter_map(|side| {
                self.selected(side).iter().find_map(|(_, (from, to))| {
                    if !self.is(*to, "*") {
                        return None;
                    }
                    let qualifier = (*to >= from + 2).then(|| self.tokens[*to - 2].text.as_str());
                    self.resolve(side, qualifier, name, depth + 1)
                })
            })),
        }
    }

    /// What `[qualifier.]name`, read in `scope`, holds.
    fn resolve(
        &self,
        mut scope: usize,
        qualifier: Option<&str>,
        name: &str,
        depth: usize,
    ) -> Option<Holds> {
        if depth > 8 {
            return None;
        }
        loop {
            let sources: Vec<&Source> = self.scopes[scope]
                .sources
                .iter()
                .filter(|(n, _)| qualifier.is_none_or(|q| q == n))
                .map(|(_, source)| source)
                .collect();
            // A query's columns are known, and a name one of them has is
            // no table's, or SQLite would call it ambiguous.
            let queried = combined(sources.iter().filter_map(|source| match source {
                Source::Query(body, names) => self.output(*body, names, name, depth + 1),
                Source::Table(_) => None,
            }));
            if queried.is_some() {
                return queried;
            }
            let tables: Vec<&str> = sources
                .iter()
                .filter_map(|source| match source {
                    Source::Table(table) => Some(table.as_str()),
                    Source::Query(..) => None,
                })
                .collect();
            if !tables.is_empty() {
                // A result column named `number` in this SELECT is the name
                // the query reads, as it is without the alias: it is no
                // ticket id, and it keeps its own reading.
                let named = self.selected(scope).into_iter().find(|(n, (from, to))| {
                    *n == Some(name) && !self.column(*from, *to).is_some_and(|at| self.is(at, name))
                });
                let number_is_select = name == "number" && qualifier.is_none() && named.is_some();
                let is_id = (name == "id" || (name == "number" && !number_is_select))
                    && tables.contains(&"tickets");
                // `jobs.ticket` is a query-only fallback, not a stored
                // column. SQLite resolves a SELECT alias first when the
                // original jobs table has no column of that name.
                if !self.aliases
                    && qualifier.is_none()
                    && name == "ticket"
                    && tables.iter().all(|t| *t == "jobs")
                    && let Some((_, (from, to))) =
                        self.selected(scope).into_iter().find(|(n, (from, to))| {
                            *n == Some(name)
                                && !self.column(*from, *to).is_some_and(|at| self.is(at, name))
                        })
                {
                    return self.holds(scope, from, to, depth + 1);
                }
                if is_id || COLUMNS.contains(&name) {
                    return Some(Holds::TicketId);
                }
                // A result column's own name, used in the same `SELECT`.
                let real = !number_is_select
                    && QUERY_ALIASES
                        .iter()
                        .any(|(table, alias, _)| *alias == name && tables.contains(table));
                return match named {
                    Some((_, (from, to))) if !real && qualifier.is_none() => {
                        self.holds(scope, from, to, depth + 1)
                    }
                    _ => Some(Holds::Other),
                };
            }
            scope = self.scopes[scope].parent?;
        }
    }

    /// The number of the literal `'t-N'` at `from..=to`.
    fn number(&self, (from, to): (usize, usize)) -> Option<&str> {
        let token = &self.tokens[from];
        let number = token.text.strip_prefix("'t-")?.strip_suffix('\'')?;
        (from == to && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .then_some(number)
    }
}

/// `sql` with each `'t-N'` compared with a ticket-id column read as `N`, or
/// the refusal of one compared with a column that is only partly a ticket id.
pub(super) fn numbered(sql: &str, aliases: bool) -> Result<String, String> {
    let parsed = parse(sql, aliases);
    let tokens = &parsed.tokens;
    let mut edits: Vec<(usize, &str)> = Vec::new();
    let mut refused = None;
    let mut edit = |column: (usize, usize), literal: (usize, usize)| {
        let Some(number) = parsed.number(literal) else {
            return;
        };
        // A literal that is part of a longer expression is left alone.
        if parsed.column(column.0, column.1).is_none() || parsed.is(literal.1 + 1, "||") {
            return;
        }
        match parsed.holds(parsed.scope_of[column.1], column.0, column.1, 0) {
            Some(Holds::TicketId) => edits.push((literal.0, number)),
            Some(Holds::Both) => {
                refused = Some(format!(
                    "ticket ids are integers; write {number} instead of 't-{number}'"
                ));
            }
            _ => {}
        }
    };
    for (i, token) in tokens.iter().enumerate() {
        if ["=", "==", "!=", "<>"].iter().any(|op| token.is(op)) && i > 0 {
            if let (Some(left), Some(right)) =
                (parsed.operand_before(i - 1), parsed.operand_after(i + 1))
            {
                edit(left, right);
                edit(right, left);
            }
        } else if token.is("in") && i > 0 && parsed.is(i + 1, "(") {
            let before = if parsed.is(i - 1, "not") {
                i.checked_sub(2)
            } else {
                Some(i - 1)
            };
            let column = before.and_then(|to| parsed.operand_before(to));
            let close = parsed.closes[i + 1];
            let (Some(column), Some(close)) = (column, close) else {
                continue;
            };
            if close > i + 2 {
                for (from, to) in parsed.items(parsed.scope_of[i + 2], i + 2, close - 1) {
                    edit(column, parsed.bare(from, to));
                }
            }
        }
    }
    if let Some(why) = refused {
        return Err(why);
    }
    edits.sort_by_key(|(literal, _)| *literal);
    let mut out = sql.to_string();
    for (literal, number) in edits.into_iter().rev() {
        // Spaces keep the number apart from a keyword written against it.
        out.replace_range(tokens[literal].at.clone(), &format!(" {number} "));
    }
    Ok(out)
}
