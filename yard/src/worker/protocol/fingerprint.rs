//! [`PROTOCOL`] moves with the messages (t-719): a fingerprint of this
//! module's types, its source with comments and whitespace left out, is
//! recorded beside the protocol number it was made at. A change to a message
//! changes the fingerprint, and the test fails until `PROTOCOL` is raised and
//! the new pair recorded. A change to a comment changes nothing.
//!
//! Types a message carries from another module (an order, a job's output,
//! a git start) are in it too: from the names this module's code uses, the
//! fingerprint follows every `struct` and `enum` named in `src/` (before its
//! tests), and the types those name in turn, so a field added to one of them
//! changes the fingerprint. So does an impl of a wire trait (`Display`,
//! `FromStr`, `From`, `TryFrom`, `Serialize`, `Deserialize`, `Default`) for
//! one of them: a type that goes over the wire as a string, like a ticket id,
//! changes its wire form there. A name defined twice counts every definition.

use super::PROTOCOL;

/// Each protocol number and the fingerprint of the messages it names, oldest
/// first. A change to the messages appends `(PROTOCOL + 1, its fingerprint)`
/// and raises `PROTOCOL` to match; an entry is never edited once a build that
/// speaks it has been deployed (protocol 1 was re-recorded when main merged in
/// before its first deploy, and again when the guard learned wire-trait impls).
const HISTORY: &[(u32, u64)] = &[
    (1, 0x6796_3fe3_ce9b_f937),
    (2, 0x11ad_0285_14e7_113b),
    (3, 0xd109_e5ef_927e_7449),
    (4, 0xc1a6_fce4_cc15_2366),
    (5, 0x0fe5_b8a7_8a80_b116),
    (6, 0x1521_b936_face_5609),
    (7, 0x7fc0_dde1_891f_4585),
    (8, 0x4623_18fb_aa25_0357),
    (9, 0x785b_de5a_3abe_822c),
    (10, 0xc2bb_7839_ab39_4168),
    (11, 0xbf75_aa36_460f_8577),
    (12, 0xc1b8_d472_1049_9567),
    (13, 0x22dd_a8b5_4c57_f3d7),
    (14, 0xcf5a_0712_b10c_a3cc),
    (15, 0x46f9_c8ea_01fe_725f),
    (16, 0x1e27_5e3a_f2a4_34c5),
];

/// `source` up to its test module (a `#[cfg(test)]` before a `mod`).
fn before_tests(source: &str) -> &str {
    let mut at = 0;
    while let Some(found) = source[at..].find("#[cfg(test)]") {
        let start = at + found;
        let after = source[start + "#[cfg(test)]".len()..].trim_start();
        if after.starts_with("mod ") || after.starts_with("pub mod ") {
            return &source[..start];
        }
        at = start + 1;
    }
    source
}

/// The fingerprint of `source`'s code before its tests: comments, whitespace
/// and the line that sets `PROTOCOL` left out, FNV-1a over what is left.
fn fingerprint(source: &str) -> u64 {
    let code = before_tests(source);
    let mut hash = FNV_START;
    for line in code.lines() {
        if line.trim_start().starts_with("pub const PROTOCOL") {
            continue;
        }
        hash = feed(hash, without_comment(line));
    }
    hash
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// `hash` after FNV-1a over `text`'s bytes, whitespace left out.
fn feed(mut hash: u64, text: &str) -> u64 {
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// The traits whose impl decides how a type is written to or read from the
/// wire: a text form (`Display`, `FromStr`), a conversion serde goes through
/// (`From`, `TryFrom`), or serde's own.
const WIRE_TRAITS: &[&str] = &[
    "Display",
    "FromStr",
    "From",
    "TryFrom",
    "Serialize",
    "Deserialize",
    "Default",
];

/// The type a wire-trait impl on `line` is for, when `line` opens one:
/// `impl Display for TicketId {` names `TicketId`.
fn wire_impl(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("impl")?;
    let (head, tail) = rest.split_once(" for ")?;
    let head = head.split('<').next_back().unwrap_or(head);
    let head = head.trim_start_matches(|c: char| !c.is_alphanumeric());
    let head = head.split('<').next().unwrap_or(head);
    let head = head.rsplit("::").next().unwrap_or(head);
    if !WIRE_TRAITS.contains(&head.trim()) {
        return None;
    }
    let tail = tail.trim_start().trim_start_matches('&');
    let name: String = tail
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Each `struct` and `enum` in `source` before its tests, and each impl of a
/// wire trait for a type, by type name: its attributes and body, comments left
/// out.
fn items(source: &str) -> Vec<(String, String)> {
    let code = before_tests(source);
    let lines: Vec<&str> = code.lines().map(without_comment).collect();
    let mut found = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim_start();
        let rest = line
            .strip_prefix("pub(crate) ")
            .or_else(|| line.strip_prefix("pub "))
            .unwrap_or(line);
        let name = if let Some(name) = wire_impl(line) {
            name
        } else if let Some(rest) = rest
            .strip_prefix("struct ")
            .or_else(|| rest.strip_prefix("enum "))
        {
            rest.chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect()
        } else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let mut first = at;
        while first > 0 && lines[first - 1].trim_start().starts_with("#[") {
            first -= 1;
        }
        let mut text = String::new();
        let mut depth = 0i32;
        for line in &lines[first..] {
            text.push_str(line);
            text.push('\n');
            let line = strip_strings(line);
            depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
            if depth <= 0 && (line.contains('}') || line.trim_end().ends_with(';')) {
                break;
            }
        }
        found.push((name, text));
    }
    found
}

/// `line` with what is inside double quotes emptied.
fn strip_strings(line: &str) -> String {
    let (mut out, mut in_string) = (String::new(), false);
    for c in line.chars() {
        if c == '"' {
            in_string = !in_string;
        }
        if !in_string {
            out.push(c);
        }
    }
    out
}

/// The capitalized names in `text`, outside strings.
fn names(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for word in strip_strings(text).split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if word.starts_with(|c: char| c.is_ascii_uppercase()) {
            found.push(word.to_string());
        }
    }
    found
}

/// Every `.rs` file under `dir`, apart from test files.
fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        if path.is_dir() {
            if file != "tests" {
                sources(&path, out);
            }
        } else if file.ends_with(".rs") && file != "tests.rs" {
            out.push(path);
        }
    }
}

/// The fingerprint of the messages in `protocol` and of every type they name,
/// found among `defined` (the items of all of `src/`), and the types those
/// name in turn.
fn fingerprint_with(protocol: &str, defined: &[(String, String)]) -> (u64, Vec<String>) {
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut texts: std::collections::BTreeSet<(String, String)> = Default::default();
    let mut todo: Vec<String> = before_tests(protocol)
        .lines()
        .filter(|line| line.contains("crate::"))
        .flat_map(names)
        .collect();
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        for (defined_name, text) in defined {
            if *defined_name == name && texts.insert((name.clone(), text.clone())) {
                todo.extend(names(text));
            }
        }
    }
    let mut hash = fingerprint(protocol);
    for (name, text) in &texts {
        hash = feed(hash, name);
        hash = feed(hash, text);
    }
    let named = texts.iter().map(|(name, _)| name.clone()).collect();
    (hash, named)
}

/// The fingerprint of the messages as the tree holds them now.
fn current() -> (u64, Vec<String>) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut defined = Vec::new();
    for file in files {
        if file.ends_with("worker/protocol.rs") {
            continue;
        }
        defined.extend(items(&std::fs::read_to_string(file).unwrap()));
    }
    fingerprint_with(include_str!("../protocol.rs"), &defined)
}

/// `line` up to a `//` that is not inside a string.
fn without_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let (mut in_string, mut escaped) = (false, false);
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes.get(at + 1) == Some(&b'/') => return &line[..at],
            _ => {}
        }
    }
    line
}

/// The messages are the ones `PROTOCOL` was recorded with.
#[test]
fn protocol_is_raised_when_the_messages_change() {
    let (now, _) = current();
    let &(last, recorded) = HISTORY.last().unwrap();
    assert_eq!(
        (last, recorded),
        (PROTOCOL, now),
        "the worker protocol's messages changed (fingerprint {now:#018x}): raise PROTOCOL to {} \
         and append ({}, {now:#018x}) to HISTORY in src/worker/protocol/fingerprint.rs",
        last + 1,
        last + 1,
    );
}

/// The history only goes up, and no fingerprint stands for two protocols.
#[test]
fn the_protocol_history_rises() {
    for pair in HISTORY.windows(2) {
        assert!(pair[0].0 < pair[1].0, "{pair:?}");
    }
    for (at, entry) in HISTORY.iter().enumerate() {
        assert!(
            HISTORY[at + 1..].iter().all(|later| later.1 != entry.1),
            "{entry:?}"
        );
    }
}

/// A comment or a blank line is not a change to the messages; a new field,
/// or a field renamed, is.
#[test]
fn the_fingerprint_follows_the_code_not_its_comments() {
    let base = "pub enum Message {\n    Register { host: String },\n}\n";
    let commented = "/// The messages.\npub enum Message {\n\n    // a worker's first line\n    Register {  host: String }, // \"x\"\n}\n";
    let field = "pub enum Message {\n    Register { host: String, protocol: u32 },\n}\n";
    let renamed = "pub enum Message {\n    Register { name: String },\n}\n";
    let in_string = "const A: &str = \"a//b\";\n";
    assert_eq!(fingerprint(base), fingerprint(commented));
    assert_ne!(fingerprint(base), fingerprint(field));
    assert_ne!(fingerprint(base), fingerprint(renamed));
    assert_ne!(fingerprint(in_string), fingerprint("const A: &str = \"a\n"));
    let tested = format!("{base}#[cfg(test)]\nmod tests {{ fn more() {{}} }}\n");
    assert_eq!(fingerprint(base), fingerprint(&tested));
}

/// A field added to a type a message carries from another module changes the
/// fingerprint; a change to a type no message names does not.
#[test]
fn the_fingerprint_follows_the_types_a_message_carries() {
    let protocol = "pub enum Message {\n    Run { order: crate::Order },\n}\n";
    let order =
        "#[derive(Serialize)]\npub struct Order {\n    pub id: i64,\n    pub at: Stamp,\n}\n";
    let stamp = "pub struct Stamp(pub i64);\n";
    let other = "pub struct Unrelated {\n    pub id: i64,\n}\n";
    let defined = |parts: &[&str]| -> Vec<(String, String)> {
        parts.iter().flat_map(|part| items(part)).collect()
    };
    let base = fingerprint_with(protocol, &defined(&[order, stamp, other]));
    assert_eq!(base.1, ["Order", "Stamp"]);
    let field = order.replace("pub id: i64,", "pub id: i64,\n    pub extra: u32,");
    assert_ne!(
        base.0,
        fingerprint_with(protocol, &defined(&[&field, stamp, other])).0
    );
    let nested = "pub struct Stamp(pub i64, pub u8);\n";
    assert_ne!(
        base.0,
        fingerprint_with(protocol, &defined(&[order, nested, other])).0
    );
    let unrelated = other.replace("pub id: i64,", "pub id: i64,\n    pub more: u8,");
    assert_eq!(
        base.0,
        fingerprint_with(protocol, &defined(&[order, stamp, &unrelated])).0
    );
}

/// A type that goes over the wire as a string changes it in its `Display` or
/// `FromStr`, not in its fields: the fingerprint follows those impls, and not
/// an impl of any other trait or an inherent one.
#[test]
fn the_fingerprint_follows_a_wire_trait_impl() {
    let protocol = "pub enum Message {\n    Run { id: crate::Id },\n}\n";
    let id = "pub struct Id(pub i64);\n";
    let display = "impl fmt::Display for Id {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {\n        write!(f, \"t-{}\", self.0)\n    }\n}\n";
    let from_str = "impl std::str::FromStr for Id {\n    type Err = String;\n    fn from_str(s: &str) -> Result<Self, String> {\n        s.strip_prefix(\"t-\").map(|n| Id(n.parse().unwrap())).ok_or_default()\n    }\n}\n";
    let inherent = "impl Id {\n    pub fn next(&self) -> i64 {\n        self.0 + 1\n    }\n}\n";
    let other_trait = "impl Ord for Id {\n    fn cmp(&self, other: &Self) -> Ordering {\n        self.0.cmp(&other.0)\n    }\n}\n";
    let defined = |parts: &[&str]| -> Vec<(String, String)> {
        parts.iter().flat_map(|part| items(part)).collect()
    };
    let base = fingerprint_with(protocol, &defined(&[id, display, from_str]));
    let renamed = display.replace("t-{}", "tk-{}");
    assert_ne!(
        base.0,
        fingerprint_with(protocol, &defined(&[id, &renamed, from_str])).0
    );
    let parsed = from_str.replace("\"t-\"", "\"tk-\"");
    assert_ne!(
        base.0,
        fingerprint_with(protocol, &defined(&[id, display, &parsed])).0
    );
    assert_eq!(
        base.0,
        fingerprint_with(
            protocol,
            &defined(&[id, display, from_str, inherent, other_trait])
        )
        .0
    );
}
