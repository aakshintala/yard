//! [`PROTOCOL`] moves with the messages (t-719): a fingerprint of this
//! module's types, its source with comments and whitespace left out, is
//! recorded beside the protocol number it was made at. A change to a message
//! changes the fingerprint, and the test fails until `PROTOCOL` is raised and
//! the new pair recorded. A change to a comment changes nothing.
//!
//! The record is generated (t-839, `docs/design/worker.md` section 2):
//! `HISTORY`, alone in `history.rs` (t-945), and `PROTOCOL`, alone in
//! `version.rs`. From `yard/`, `UPDATE_PROTOCOL=1 cargo test -q fingerprint`
//! appends `(last + 1, the fingerprint)` to `history.rs` and writes that
//! number to `version.rs` when the messages differ from the last entry, and
//! changes nothing when they match; it writes no other file. A merge of main
//! takes main's two files and runs it (yard's repo lists both under
//! `generated`), so the number rises at most once over main's.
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
/// to `history.rs`, which holds nothing but the list, and raises `PROTOCOL`
/// to match, both by the regenerate command above; an
/// entry is never edited once a build that speaks it has been deployed (protocol 1 was re-recorded when main merged in
/// before its first deploy, and again when the guard learned wire-trait impls).
const HISTORY: &[(u32, u64)] = include!("history.rs");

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
/// and the lines that set or bring in `PROTOCOL` left out, FNV-1a over what
/// is left.
fn fingerprint(source: &str) -> u64 {
    let code = before_tests(source);
    let mut hash = FNV_START;
    for line in code.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pub const PROTOCOL")
            || trimmed == "pub use version::PROTOCOL;"
            || trimmed == "mod version;"
        {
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

/// The entries of `HISTORY` in `source`, `history.rs`'s text.
fn recorded(source: &str) -> Vec<(u32, u64)> {
    let mut lines = source.lines().skip_while(|line| line.trim() != "&[");
    lines.next();
    lines
        .take_while(|line| line.trim() != "]")
        .map(|line| {
            let entry = line.trim().trim_start_matches('(').trim_end_matches("),");
            let (number, print) = entry
                .split_once(',')
                .expect("an entry is (number, fingerprint)");
            let print = print.trim().trim_start_matches("0x").replace('_', "");
            (
                number.trim().parse().expect("a protocol number"),
                u64::from_str_radix(&print, 16).expect("a hex fingerprint"),
            )
        })
        .collect()
}

/// `print` as `HISTORY` writes it: `0x6796_3fe3_ce9b_f937`.
fn hex(print: u64) -> String {
    let digits = format!("{print:016x}");
    let groups: Vec<&str> = (0..4).map(|at| &digits[at * 4..at * 4 + 4]).collect();
    format!("0x{}", groups.join("_"))
}

/// `version.rs` for protocol `number`.
fn version_file(number: u32) -> String {
    format!("pub const PROTOCOL: u32 = {number};\n")
}

/// `history.rs`'s text and `version.rs`'s for messages whose fingerprint is
/// `now`, given `history.rs`'s text `source`: unchanged when the last entry of
/// `HISTORY` has `now`; else with `(last + 1, now)` appended, even when an
/// older entry has `now` (a revert), since numbers only go up.
fn regenerate(source: &str, now: u64) -> (String, String) {
    let &(last, print) = recorded(source).last().expect("HISTORY has an entry");
    if print == now {
        return (source.to_string(), version_file(last));
    }
    let end = source.rfind("\n]").expect("HISTORY's end");
    let entry = format!("\n    ({}, {}),", last + 1, hex(now));
    let text = format!("{}{entry}{}", &source[..end], &source[end..]);
    (text, version_file(last + 1))
}

/// What `UPDATE_PROTOCOL=1` does: regenerate `history.rs` and `version.rs`
/// in `dir`, and no other file, for messages whose fingerprint is `now`. A
/// changed file is written beside itself and renamed over, so an interruption
/// leaves each file whole; if it comes between the two renames, `history.rs` is
/// new and `version.rs` old, and the next run, seeing the messages match the
/// last entry, writes `version.rs` again.
fn write_record(dir: &std::path::Path, now: u64) {
    let (this, version) = (dir.join("history.rs"), dir.join("version.rs"));
    let (text, number) = regenerate(&std::fs::read_to_string(&this).unwrap(), now);
    let mut staged = Vec::new();
    for (path, new) in [(this, text), (version, number)] {
        if std::fs::read_to_string(&path).ok().as_deref() != Some(new.as_str()) {
            let temp = path.with_extension("rs.new");
            std::fs::write(&temp, new).unwrap();
            staged.push((temp, path));
        }
    }
    for (temp, path) in staged {
        std::fs::rename(temp, path).unwrap();
    }
}

/// The entry point: with `switch` (the value of `UPDATE_PROTOCOL`) `1`,
/// record the current messages' fingerprint in `dir` and say so; else do
/// nothing.
fn record_if_asked(switch: Option<&str>, dir: &std::path::Path) -> bool {
    let asked = switch == Some("1");
    if asked {
        write_record(dir, current().0);
    }
    asked
}

/// The messages are the ones `PROTOCOL` was recorded with. With
/// `UPDATE_PROTOCOL=1`, it records them instead: see the module doc.
#[test]
fn protocol_is_raised_when_the_messages_change() {
    let (now, _) = current();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/worker/protocol");
    let switch = crate::testing::opt_in("UPDATE_PROTOCOL");
    if record_if_asked(switch.as_deref(), &dir) {
        return;
    }
    let &(last, recorded) = HISTORY.last().unwrap();
    assert_eq!(
        (last, recorded),
        (PROTOCOL, now),
        "the worker protocol's messages changed (fingerprint {now:#018x}): from yard/, run \
         `UPDATE_PROTOCOL=1 cargo test -q fingerprint` to raise PROTOCOL to {} and record it",
        last + 1,
    );
}

/// The history only goes up, one at a time, and no entry repeats the one
/// before it. An older fingerprint may come back under a new number (a
/// revert): a worker built at the number between speaks other messages.
#[test]
fn the_protocol_history_rises() {
    for pair in HISTORY.windows(2) {
        assert!(pair[0].0 < pair[1].0, "{pair:?}");
        assert_ne!(pair[0].1, pair[1].1, "{pair:?}");
    }
    assert_eq!(
        recorded(include_str!("history.rs")),
        HISTORY,
        "the regenerate command reads HISTORY as it is compiled"
    );
}

/// The text of a record at protocol 2: `history.rs`'s shape, cut short.
const RECORD: &str = "&[\n    (1, 0x0000_0000_0000_0011),\n    (2, 0x0000_0000_0000_0022),\n]\n";

/// Unchanged messages leave both files as they are.
#[test]
fn regenerating_unchanged_messages_changes_nothing() {
    let (text, version) = regenerate(RECORD, 0x22);
    assert_eq!(text, RECORD);
    assert_eq!(version, version_file(2));
    let real = include_str!("history.rs");
    let &(last, print) = recorded(real).last().unwrap();
    assert_eq!(
        regenerate(real, print),
        (real.to_string(), include_str!("version.rs").to_string())
    );
    assert_eq!(include_str!("version.rs"), version_file(last));
}

/// Changed messages append exactly one entry and raise `version.rs` by one;
/// regenerating again appends nothing more.
#[test]
fn regenerating_changed_messages_appends_one_entry() {
    let (text, version) = regenerate(RECORD, 0xabcd_0123_4567_89ef);
    assert_eq!(
        text,
        RECORD.replace("0022),\n]", "0022),\n    (3, 0xabcd_0123_4567_89ef),\n]")
    );
    assert_eq!(version, "pub const PROTOCOL: u32 = 3;\n");
    assert_eq!(
        recorded(&text),
        [(1, 0x11), (2, 0x22), (3, 0xabcd_0123_4567_89ef)]
    );
    assert_eq!(regenerate(&text, 0xabcd_0123_4567_89ef), (text, version));
}

/// A branch that raised to 3 merges main, which raised to 3 for other
/// messages: taking main's files and regenerating gives 4, and a branch whose
/// messages match main's appends nothing.
#[test]
fn regenerating_after_a_merge_of_main_rises_once_over_main() {
    let (main, main_version) = regenerate(RECORD, 0x33);
    assert_eq!(main_version, version_file(3));
    let (merged, version) = regenerate(&main, 0x44);
    assert_eq!(version, version_file(4));
    assert_eq!(recorded(&merged).last(), Some(&(4, 0x44)));
    assert_eq!(recorded(&merged).len(), 4);
    assert_eq!(regenerate(&main, 0x33), (main, main_version));
}

/// Messages put back to an older protocol's still take a new number: a
/// worker built at the number between sends other messages.
#[test]
fn regenerating_a_revert_appends_a_new_number() {
    let (text, version) = regenerate(RECORD, 0x11);
    assert_eq!(version, version_file(3));
    assert_eq!(recorded(&text), [(1, 0x11), (2, 0x22), (3, 0x11)]);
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

/// The entry point's writes, on fixture files: changed messages rewrite both
/// files, and the same messages again leave both byte-identical.
#[test]
fn writing_the_record_updates_both_files_and_only_when_the_messages_changed() {
    let dir = crate::testing::TempDir::new("fingerprint", "record");
    let (this, version) = (dir.path().join("history.rs"), dir.path().join("version.rs"));
    std::fs::write(&this, RECORD).unwrap();
    std::fs::write(&version, version_file(2)).unwrap();

    write_record(dir.path(), 0x22);
    assert_eq!(std::fs::read_to_string(&this).unwrap(), RECORD);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(2));

    write_record(dir.path(), 0x99);
    let after = std::fs::read_to_string(&this).unwrap();
    assert_eq!(
        after,
        RECORD.replace("0022),\n]", "0022),\n    (3, 0x0000_0000_0000_0099),\n]")
    );
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(3));

    write_record(dir.path(), 0x99);
    assert_eq!(std::fs::read_to_string(&this).unwrap(), after);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(3));
}

/// The entry point, on fixture files: only `UPDATE_PROTOCOL=1` writes; with
/// unchanged messages it leaves both files byte-identical; with changed ones
/// it appends one entry holding `current()`'s fingerprint; no staged file
/// stays behind.
#[test]
fn only_the_opt_in_records_and_it_leaves_no_staged_file() {
    let (now, _) = current();
    let old = RECORD.replace("0x0000_0000_0000_0022", "0x0000_0000_0000_0023");
    let same = RECORD.replace("0x0000_0000_0000_0022", &format!("{now:#018x}"));
    let names = |dir: &std::path::Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let dir = crate::testing::TempDir::new("fingerprint", "entry");
    let (this, version) = (dir.path().join("history.rs"), dir.path().join("version.rs"));
    std::fs::write(&this, &old).unwrap();
    std::fs::write(&version, version_file(2)).unwrap();
    for switch in [None, Some("0"), Some("")] {
        assert!(!record_if_asked(switch, dir.path()));
        assert_eq!(std::fs::read_to_string(&this).unwrap(), old);
        assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(2));
    }
    assert!(record_if_asked(Some("1"), dir.path()));
    assert_eq!(
        recorded(&std::fs::read_to_string(&this).unwrap()).last(),
        Some(&(3, now))
    );
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(3));
    assert_eq!(names(dir.path()), ["history.rs", "version.rs"]);
    // Unchanged messages: a second run, and a run on a record already at `now`.
    let (done, number) = (
        std::fs::read_to_string(&this).unwrap(),
        std::fs::read_to_string(&version).unwrap(),
    );
    assert!(record_if_asked(Some("1"), dir.path()));
    assert_eq!(std::fs::read_to_string(&this).unwrap(), done);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), number);
    std::fs::write(&this, &same).unwrap();
    assert!(record_if_asked(Some("1"), dir.path()));
    assert_eq!(std::fs::read_to_string(&this).unwrap(), same);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(2));
    assert_eq!(names(dir.path()), ["history.rs", "version.rs"]);
}

/// An interruption between the two renames leaves `history.rs` new and
/// `version.rs` old; the next run repairs `version.rs`.
#[test]
fn a_run_after_an_interruption_between_the_renames_repairs_version_rs() {
    let dir = crate::testing::TempDir::new("fingerprint", "half");
    let (this, version) = (dir.path().join("history.rs"), dir.path().join("version.rs"));
    let (text, _) = regenerate(RECORD, 0x99);
    std::fs::write(&this, &text).unwrap();
    std::fs::write(&version, version_file(2)).unwrap();
    write_record(dir.path(), 0x99);
    assert_eq!(std::fs::read_to_string(&this).unwrap(), text);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(3));
}

/// A merge of main takes main's `history.rs` (at 3, for other messages) over
/// the branch's, which also raised to 3; the branch's `version.rs` says 3.
/// Regenerating appends exactly one entry, sets `version.rs` to it, and
/// writes no other file: a code file beside them stays as it was.
#[test]
fn regenerating_on_mains_history_appends_one_entry_and_sets_version_rs() {
    let dir = crate::testing::TempDir::new("fingerprint", "merge");
    let (history, version, code) = (
        dir.path().join("history.rs"),
        dir.path().join("version.rs"),
        dir.path().join("fingerprint.rs"),
    );
    let (main, _) = regenerate(RECORD, 0x33);
    std::fs::write(&history, &main).unwrap();
    std::fs::write(&version, version_file(3)).unwrap();
    std::fs::write(&code, "fn branch_change() {}\n").unwrap();
    write_record(dir.path(), 0x44);
    let merged = std::fs::read_to_string(&history).unwrap();
    assert_eq!(
        merged,
        main.replace("0033),\n]", "0033),\n    (4, 0x0000_0000_0000_0044),\n]")
    );
    assert_eq!(
        recorded(&merged),
        [(1, 0x11), (2, 0x22), (3, 0x33), (4, 0x44)]
    );
    assert_eq!(std::fs::read_to_string(&version).unwrap(), version_file(4));
    assert_eq!(
        std::fs::read_to_string(&code).unwrap(),
        "fn branch_change() {}\n"
    );
}
