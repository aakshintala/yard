//! [`PROTOCOL`] moves with the messages (t-719): a fingerprint of this
//! module's types, its source with comments and whitespace left out, is
//! recorded beside the protocol number it was made at. A change to a message
//! changes the fingerprint, and the test fails until `PROTOCOL` is raised and
//! the new pair recorded. A change to a comment changes nothing.
//!
//! Types a message carries from another module (an order, a job's output)
//! are not in the fingerprint: a change to one that a worker of the last
//! build cannot read raises `PROTOCOL` by hand.

use super::PROTOCOL;

/// Each protocol number and the fingerprint of the messages it names, oldest
/// first. A change to the messages appends `(PROTOCOL + 1, its fingerprint)`
/// and raises `PROTOCOL` to match; an entry is never edited.
const HISTORY: &[(u32, u64)] = &[(1, 0x814c_8c11_a2ec_aecc)];

/// The fingerprint of `source`'s code before its tests: comments, whitespace
/// and the line that sets `PROTOCOL` left out, FNV-1a over what is left.
fn fingerprint(source: &str) -> u64 {
    let code = source.split("#[cfg(test)]").next().unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for line in code.lines() {
        if line.trim_start().starts_with("pub const PROTOCOL") {
            continue;
        }
        for byte in without_comment(line).bytes() {
            if byte.is_ascii_whitespace() {
                continue;
            }
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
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
    let now = fingerprint(include_str!("../protocol.rs"));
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
