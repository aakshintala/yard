//! The few regular expressions the lint's rules are written in, matched by a
//! small backtracking engine, so the lint needs no crate beyond `toml`.
//!
//! It takes what the rules use, with the `regex` crate's meaning: literals,
//! `\b \s \w`, escaped punctuation, classes such as `[^;]` and `[{;]`,
//! groups `( )` and `(?: )`, `|`, the greedy `* + ?`, and `^` at the start
//! of the text searched. `\s`, `\w` and `\b` are Unicode's, as there.
//! Matches are leftmost-first, the alternative or repetition written first
//! preferred, as there; a group repeated keeps its last match.

use std::ops::Range;

#[derive(Clone, Debug)]
enum Class {
    Word,
    Space,
    /// A bracketed set of single chars, or its complement.
    Set {
        negated: bool,
        chars: Vec<char>,
    },
    Char(char),
}

impl Class {
    fn matches(&self, c: char) -> bool {
        match self {
            Class::Word => is_word(c),
            Class::Space => c.is_whitespace(),
            Class::Set { negated, chars } => chars.contains(&c) != *negated,
            Class::Char(want) => c == *want,
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Clone, Debug)]
enum Node {
    One(Class),
    WordBoundary,
    Start,
    Group(Box<Node>, Option<usize>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, usize, bool),
}

#[derive(Clone, Debug)]
enum Inst {
    One(Class),
    /// A run of `min` or more chars of one class, longest first.
    Run(Class, usize),
    WordBoundary,
    Start,
    Split(usize, usize),
    Jump(usize),
    Save(usize),
    Match,
}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Regex {
    program: Vec<Inst>,
    slots: usize,
    /// The ASCII bytes a match can start with, when they are known.
    first: Option<[bool; 128]>,
}

/// One match: its offsets in the text searched.
#[derive(Clone, Copy, Debug)]
pub struct Match<'t> {
    text: &'t str,
    start: usize,
    end: usize,
}

impl<'t> Match<'t> {
    pub fn start(&self) -> usize {
        self.start
    }
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }
    pub fn as_str(&self) -> &'t str {
        &self.text[self.start..self.end]
    }
}

/// A match and its groups, group 0 the whole match.
#[derive(Clone, Debug)]
pub struct Captures<'t> {
    text: &'t str,
    slots: Vec<Option<usize>>,
}

impl<'t> Captures<'t> {
    pub fn get(&self, group: usize) -> Option<Match<'t>> {
        match (self.slots.get(2 * group)?, self.slots.get(2 * group + 1)?) {
            (Some(start), Some(end)) => Some(Match {
                text: self.text,
                start: *start,
                end: *end,
            }),
            _ => None,
        }
    }
}

impl std::ops::Index<usize> for Captures<'_> {
    type Output = str;
    fn index(&self, group: usize) -> &str {
        self.get(group)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no group {group}"))
    }
}

impl Regex {
    /// Compiles `pattern`, or says where it is not of the supported form.
    pub fn new(pattern: &str) -> Result<Regex, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut parser = Parser {
            chars: &chars,
            at: 0,
            groups: 0,
        };
        let node = parser.alternation()?;
        if parser.at != chars.len() {
            return Err(format!("{pattern}: unexpected {:?}", chars[parser.at]));
        }
        let mut program = vec![Inst::Save(0)];
        compile(&node, &mut program);
        program.push(Inst::Save(1));
        program.push(Inst::Match);
        let first = first_bytes(&program);
        Ok(Regex {
            program,
            slots: 2 * (parser.groups + 1),
            first,
        })
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.captures(text).is_some()
    }

    pub fn captures<'t>(&self, text: &'t str) -> Option<Captures<'t>> {
        self.captures_iter(text).next()
    }

    pub fn find_iter<'r, 't>(&'r self, text: &'t str) -> impl Iterator<Item = Match<'t>> + 'r
    where
        't: 'r,
    {
        self.captures_iter(text).map(|c| c.get(0).unwrap())
    }

    pub fn captures_iter<'r, 't>(&'r self, text: &'t str) -> impl Iterator<Item = Captures<'t>> + 'r
    where
        't: 'r,
    {
        let mut from = 0;
        std::iter::from_fn(move || {
            while from <= text.len() {
                let start = self.next_start(text, from)?;
                if let Some(slots) = self.run(text, start) {
                    let end = slots[1].unwrap();
                    from = if end > start {
                        end
                    } else {
                        start + text[start..].chars().next().map_or(1, char::len_utf8)
                    };
                    return Some(Captures { text, slots });
                }
                from = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
            None
        })
    }

    /// The next char boundary at or after `from` a match may start at.
    fn next_start(&self, text: &str, from: usize) -> Option<usize> {
        let bytes = text.as_bytes();
        match &self.first {
            Some(set) => (from..bytes.len()).find(|&i| bytes[i] < 128 && set[bytes[i] as usize]),
            None => (from..=bytes.len()).find(|&i| text.is_char_boundary(i)),
        }
    }

    /// The slots of the match starting at `start`, if one does.
    fn run(&self, text: &str, start: usize) -> Option<Vec<Option<usize>>> {
        enum Back {
            Try(usize, usize),
            Restore(usize, Option<usize>),
            /// A run that matched up to `end` may give back chars down to `min_end`.
            Run {
                pc: usize,
                end: usize,
                min_end: usize,
            },
        }
        let mut slots = vec![None; self.slots];
        let mut stack = vec![Back::Try(0, start)];
        'outer: while let Some(back) = stack.pop() {
            let (mut pc, mut at) = match back {
                Back::Try(pc, at) => (pc, at),
                Back::Restore(slot, old) => {
                    slots[slot] = old;
                    continue;
                }
                Back::Run { pc, end, min_end } => {
                    let shorter = prev_boundary(text, end);
                    if shorter > min_end {
                        stack.push(Back::Run {
                            pc,
                            end: shorter,
                            min_end,
                        });
                    }
                    (pc + 1, shorter)
                }
            };
            loop {
                match &self.program[pc] {
                    Inst::Match => return Some(slots),
                    Inst::One(class) => match text[at..].chars().next() {
                        Some(c) if class.matches(c) => {
                            at += c.len_utf8();
                            pc += 1;
                        }
                        _ => continue 'outer,
                    },
                    Inst::Run(class, min) => {
                        let begin = at;
                        let mut count = 0;
                        let mut min_end = at;
                        for c in text[at..].chars() {
                            if !class.matches(c) {
                                break;
                            }
                            at += c.len_utf8();
                            count += 1;
                            if count == *min {
                                min_end = at;
                            }
                        }
                        if count < *min {
                            continue 'outer;
                        }
                        if *min == 0 {
                            min_end = begin;
                        }
                        if at > min_end {
                            stack.push(Back::Run {
                                pc,
                                end: at,
                                min_end,
                            });
                        }
                        pc += 1;
                    }
                    Inst::WordBoundary => {
                        let before = text[..at].chars().next_back().is_some_and(is_word);
                        let after = text[at..].chars().next().is_some_and(is_word);
                        if before == after {
                            continue 'outer;
                        }
                        pc += 1;
                    }
                    Inst::Start => {
                        if at != 0 {
                            continue 'outer;
                        }
                        pc += 1;
                    }
                    Inst::Split(first, second) => {
                        stack.push(Back::Try(*second, at));
                        pc = *first;
                    }
                    Inst::Jump(to) => pc = *to,
                    Inst::Save(slot) => {
                        stack.push(Back::Restore(*slot, slots[*slot]));
                        slots[*slot] = Some(at);
                        pc += 1;
                    }
                }
            }
        }
        None
    }
}

fn prev_boundary(text: &str, end: usize) -> usize {
    text[..end]
        .chars()
        .next_back()
        .map_or(end, |c| end - c.len_utf8())
}

fn compile(node: &Node, out: &mut Vec<Inst>) {
    match node {
        Node::One(class) => out.push(Inst::One(class.clone())),
        Node::WordBoundary => out.push(Inst::WordBoundary),
        Node::Start => out.push(Inst::Start),
        Node::Group(inner, None) => compile(inner, out),
        Node::Group(inner, Some(n)) => {
            out.push(Inst::Save(2 * n));
            compile(inner, out);
            out.push(Inst::Save(2 * n + 1));
        }
        Node::Concat(parts) => parts.iter().for_each(|p| compile(p, out)),
        Node::Alt(options) => {
            // Split to each option in turn; every option jumps past the last.
            let mut jumps = Vec::new();
            for (i, option) in options.iter().enumerate() {
                if i + 1 < options.len() {
                    let split = out.len();
                    out.push(Inst::Split(split + 1, 0));
                    compile(option, out);
                    jumps.push(out.len());
                    out.push(Inst::Jump(0));
                    let next = out.len();
                    out[split] = Inst::Split(split + 1, next);
                } else {
                    compile(option, out);
                }
            }
            let end = out.len();
            for jump in jumps {
                out[jump] = Inst::Jump(end);
            }
        }
        Node::Repeat(inner, min, many) => {
            if let (Node::One(class), true) = (inner.as_ref(), *many) {
                out.push(Inst::Run(class.clone(), *min));
                return;
            }
            for _ in 0..*min {
                compile(inner, out);
            }
            let split = out.len();
            out.push(Inst::Split(split + 1, 0));
            compile(inner, out);
            if *many {
                out.push(Inst::Jump(split));
            }
            let end = out.len();
            out[split] = Inst::Split(split + 1, end);
        }
    }
}

/// The ASCII bytes a match must start with, when every way into the
/// program meets a literal char first.
fn first_bytes(program: &[Inst]) -> Option<[bool; 128]> {
    let mut set = [false; 128];
    let mut seen = vec![false; program.len()];
    let mut todo = vec![0];
    while let Some(pc) = todo.pop() {
        if std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        match &program[pc] {
            Inst::One(Class::Char(c)) | Inst::Run(Class::Char(c), 1..) if c.is_ascii() => {
                set[*c as usize] = true;
            }
            Inst::Save(_) | Inst::WordBoundary | Inst::Start => todo.push(pc + 1),
            Inst::Jump(to) => todo.push(*to),
            Inst::Split(a, b) => todo.extend([*a, *b]),
            _ => return None,
        }
    }
    Some(set)
}

struct Parser<'p> {
    chars: &'p [char],
    at: usize,
    groups: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn alternation(&mut self) -> Result<Node, String> {
        let mut options = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.at += 1;
            options.push(self.concat()?);
        }
        Ok(if options.len() == 1 {
            options.pop().unwrap()
        } else {
            Node::Alt(options)
        })
    }

    fn concat(&mut self) -> Result<Node, String> {
        let mut parts = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            parts.push(self.repeat(atom)?);
        }
        Ok(Node::Concat(parts))
    }

    fn repeat(&mut self, atom: Node) -> Result<Node, String> {
        let (min, many) = match self.peek() {
            Some('*') => (0, true),
            Some('+') => (1, true),
            Some('?') => (0, false),
            _ => return Ok(atom),
        };
        self.at += 1;
        if matches!(self.peek(), Some('*' | '+' | '?' | '{')) {
            return Err(format!("unsupported quantifier at {}", self.at));
        }
        Ok(Node::Repeat(Box::new(atom), min, many))
    }

    fn atom(&mut self) -> Result<Node, String> {
        let c = self.peek().unwrap();
        self.at += 1;
        match c {
            '(' => {
                let index = if self.chars[self.at..].starts_with(&['?', ':']) {
                    self.at += 2;
                    None
                } else {
                    self.groups += 1;
                    Some(self.groups)
                };
                let inner = self.alternation()?;
                if self.peek() != Some(')') {
                    return Err("unclosed group".into());
                }
                self.at += 1;
                Ok(Node::Group(Box::new(inner), index))
            }
            '[' => self.set(),
            '\\' => self.escape(),
            '^' => Ok(Node::Start),
            '.' | '$' | '{' | '*' | '+' | '?' => Err(format!("unsupported {c:?}")),
            c => Ok(Node::One(Class::Char(c))),
        }
    }

    fn escape(&mut self) -> Result<Node, String> {
        let c = self.peek().ok_or("trailing backslash")?;
        self.at += 1;
        Ok(match c {
            'b' => Node::WordBoundary,
            's' => Node::One(Class::Space),
            'w' => Node::One(Class::Word),
            c if c.is_ascii_punctuation() => Node::One(Class::Char(c)),
            c => return Err(format!("unsupported escape \\{c}")),
        })
    }

    fn set(&mut self) -> Result<Node, String> {
        let negated = self.peek() == Some('^');
        if negated {
            self.at += 1;
        }
        let mut chars = Vec::new();
        loop {
            match self.peek() {
                None => return Err("unclosed class".into()),
                Some(']') => {
                    self.at += 1;
                    break;
                }
                Some('\\') => {
                    self.at += 1;
                    let c = self.peek().ok_or("trailing backslash")?;
                    if !c.is_ascii_punctuation() {
                        return Err(format!("unsupported class escape \\{c}"));
                    }
                    chars.push(c);
                    self.at += 1;
                }
                Some('-') if !chars.is_empty() && self.chars.get(self.at + 1) != Some(&']') => {
                    return Err("class ranges are not supported".into());
                }
                Some(c) => {
                    chars.push(c);
                    self.at += 1;
                }
            }
        }
        Ok(Node::One(Class::Set { negated, chars }))
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    fn finds(pattern: &str, text: &str) -> Vec<String> {
        Regex::new(pattern)
            .unwrap()
            .find_iter(text)
            .map(|m| m.as_str().to_string())
            .collect()
    }

    #[test]
    fn literals_classes_and_boundaries_match_as_the_regex_crate_does() {
        assert_eq!(
            finds(
                r"\benv\s*::\s*(var|var_os)\b",
                "env::var env :: var_os my_env::var env::vars"
            ),
            ["env::var", "env :: var_os"]
        );
        assert_eq!(
            finds(r"\btemp_dir\s*\(\s*\)", "temp_dir( ) xtemp_dir()"),
            ["temp_dir( )"]
        );
        assert_eq!(finds(r"[{;]", "a{b;c"), ["{", ";"]);
        assert_eq!(
            finds(r"\buse\s[^;]*;", "use a::{b,\nc}; use d;"),
            ["use a::{b,\nc};", "use d;"]
        );
        assert_eq!(finds(r"\bé\b", "é xé"), ["é"]);
    }

    #[test]
    fn groups_capture_their_last_match_and_alternatives_prefer_the_first() {
        let re = Regex::new(r"\bvar\b(\s+as\s+(\w+))?").unwrap();
        let caps: Vec<_> = re.captures_iter("var as v, var").collect();
        assert_eq!(&caps[0][2], "v");
        assert!(caps[1].get(2).is_none());
        let re = Regex::new(r"((?:#\s*\[[^\]]*\]\s*)*)\bmod\s+(\w+)\s*;").unwrap();
        let caps = re
            .captures("#[cfg(test)]\n#[path = \"x\"]\nmod unit;")
            .unwrap();
        assert_eq!(&caps[2], "unit");
        assert!(caps[1].ends_with("]\n"));
        assert_eq!(finds("a|ab", "ab"), ["a"]);
        assert_eq!(
            finds(
                r"#\s*\[\s*(\w+\s*::\s*)*test\s*\]",
                "#[tokio::test] #[ test ]"
            ),
            ["#[tokio::test]", "#[ test ]"]
        );
    }

    #[test]
    fn a_start_anchor_holds_only_at_the_start_of_the_text() {
        let re = Regex::new(r"^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*[{;]").unwrap();
        assert!(re.is_match("pub(crate) mod a {"));
        assert!(re.is_match("mod a;"));
        assert!(!re.is_match("fn f() {} mod a;"));
    }

    #[test]
    fn a_run_gives_back_chars_for_what_follows() {
        assert_eq!(finds(r"\w+b", "aaab"), ["aaab"]);
        assert_eq!(finds(r"a[^;]*b", "a x b y b;"), ["a x b y b"]);
        assert!(Regex::new("a{2}").is_err());
    }
}
