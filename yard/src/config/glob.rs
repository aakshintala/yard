//! Path globs for `merge_uncounted` and `merge_always_full`.
//!
//! `*` matches any run of characters but `/`, `**` any run including `/`,
//! `?` one character but `/`, and `[abc]`, `[a-z]` or `[!a]` one character
//! of a class. A glob with no `/` matches a file's name at any depth, as in
//! `.gitignore`: `Cargo.lock` matches `yard/Cargo.lock`.

use std::fmt;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    text: String,
    parts: Vec<Part>,
    /// No `/` in the glob: it is matched against the file's name.
    name_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Char(char),
    Any,
    Star,
    DoubleStar,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Glob {
    pub fn parse(text: &str) -> Result<Glob, String> {
        if text.is_empty() {
            return Err("a glob may not be empty".to_string());
        }
        let mut parts = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '*' if chars.peek() == Some(&'*') => {
                    chars.next();
                    if chars.peek() == Some(&'*') {
                        return Err(format!("glob `{text}`: `***` is not a pattern"));
                    }
                    parts.push(Part::DoubleStar);
                }
                '*' => parts.push(Part::Star),
                '?' => parts.push(Part::Any),
                '[' => {
                    let negated = chars.next_if(|c| *c == '!').is_some();
                    let mut ranges = Vec::new();
                    loop {
                        match chars.next() {
                            None => return Err(format!("glob `{text}`: `[` is not closed")),
                            Some(']') if !ranges.is_empty() => break,
                            Some(']') => {
                                return Err(format!("glob `{text}`: `[]` is an empty class"));
                            }
                            Some(low) => match chars.next_if(|c| *c == '-') {
                                Some(_) => match chars.next() {
                                    Some(high) if high != ']' && low <= high => {
                                        ranges.push((low, high));
                                    }
                                    _ => {
                                        return Err(format!(
                                            "glob `{text}`: a range in `[...]` is not well formed"
                                        ));
                                    }
                                },
                                None => ranges.push((low, low)),
                            },
                        }
                    }
                    parts.push(Part::Class { negated, ranges });
                }
                ']' => return Err(format!("glob `{text}`: `]` has no `[`")),
                c => parts.push(Part::Char(c)),
            }
        }
        Ok(Glob {
            text: text.to_string(),
            name_only: !text.contains('/'),
            parts,
        })
    }

    /// Whether `path`, relative to the repo root, matches.
    pub(crate) fn matches(&self, path: &str) -> bool {
        let subject = match self.name_only {
            true => path.rsplit('/').next().unwrap_or(path),
            false => path,
        };
        let subject: Vec<char> = subject.chars().collect();
        matches(&self.parts, &subject)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }
}

/// Whether any of `globs` matches `path`.
pub(crate) fn any_matches(globs: &[Glob], path: &str) -> bool {
    globs.iter().any(|glob| glob.matches(path))
}

fn matches(parts: &[Part], subject: &[char]) -> bool {
    let Some((first, rest)) = parts.split_first() else {
        return subject.is_empty();
    };
    match first {
        // `**/` also matches no directory at all.
        Part::DoubleStar => {
            matches!(rest.first(), Some(Part::Char('/'))) && matches(&rest[1..], subject)
                || (0..=subject.len()).any(|skip| matches(rest, &subject[skip..]))
        }
        Part::Star => {
            let run = subject.iter().take_while(|c| **c != '/').count();
            (0..=run).any(|skip| matches(rest, &subject[skip..]))
        }
        _ => match subject.split_first() {
            Some((c, tail)) if one(first, *c) => matches(rest, tail),
            _ => false,
        },
    }
}

fn one(part: &Part, c: char) -> bool {
    match part {
        Part::Char(want) => *want == c,
        Part::Any => c != '/',
        Part::Class { negated, ranges } => {
            c != '/' && negated ^ ranges.iter().any(|(low, high)| (*low..=*high).contains(&c))
        }
        Part::Star | Part::DoubleStar => false,
    }
}

impl fmt::Display for Glob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl<'de> Deserialize<'de> for Glob {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Glob, D::Error> {
        let text = String::deserialize(deserializer)?;
        Glob::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(text: &str) -> Glob {
        Glob::parse(text).unwrap()
    }

    #[test]
    fn a_glob_with_no_slash_matches_the_name_at_any_depth() {
        assert!(glob("Cargo.lock").matches("Cargo.lock"));
        assert!(glob("Cargo.lock").matches("yard/Cargo.lock"));
        assert!(glob("*.snap").matches("a/b/c.snap"));
        assert!(!glob("*.snap").matches("a/b/c.snapx"));
    }

    #[test]
    fn a_glob_with_a_slash_matches_the_whole_path() {
        assert!(glob("yard/tests/*.rs").matches("yard/tests/end.rs"));
        assert!(!glob("yard/tests/*.rs").matches("yard/tests/a/end.rs"));
        assert!(glob("yard/tests/**").matches("yard/tests/a/end.rs"));
        assert!(glob("docs/**/*.md").matches("docs/design/x.md"));
        assert!(glob("docs/**/*.md").matches("docs/x.md"));
        assert!(!glob("docs/*.md").matches("yard/docs/x.md"));
        assert!(glob("src/[a-c]?.rs").matches("src/b1.rs"));
        assert!(!glob("src/[!a-c]?.rs").matches("src/b1.rs"));
    }

    #[test]
    fn a_glob_that_does_not_parse_is_refused() {
        for bad in ["", "src/[ab", "src/[]", "a]", "***", "[z-a]"] {
            assert!(Glob::parse(bad).is_err(), "{bad}");
        }
    }
}
