//! Fixed-part hashes and comparisons for resumed activation briefs.
//!
//! Edit it when the recorded fixed part or its change notices change.

use super::{Brief, FIXED_CLOSE, FIXED_OPEN, Part, heading};

impl Brief {
    /// SHA-256 of the stable part (parts 1 to 3), in hex.
    pub fn stable_hash(&self) -> String {
        let text = self.text();
        sha256_hex(&text.as_bytes()[..self.stable_bytes])
    }

    /// The parts the stable part is made of, in order.
    fn fixed_parts(&self) -> &[Part] {
        let mut bytes = 0;
        let count = self
            .parts
            .iter()
            .take_while(|part| {
                let inside = bytes < self.stable_bytes;
                bytes += part.text.len();
                inside
            })
            .count();
        &self.parts[..count]
    }

    /// What a session records of the fixed part it holds
    /// (`sessions.fixed_hash`, roles.md section 10): [`Brief::stable_hash`],
    /// then `part<n>=<hash>` for each of its parts and `L-<id>=<hash>` for
    /// each `always` lesson, each hash the first 16 hex of its SHA-256. A
    /// resume compares it piece by piece, so it sends only what changed.
    pub fn fixed_record(&self) -> String {
        let mut record = self.stable_hash();
        for (index, part) in self.fixed_parts().iter().enumerate() {
            record += &format!(" part{}={}", index + 1, piece_hash(&part.text));
        }
        for (id, line) in &self.always_lines {
            record += &format!(" L-{id}={}", piece_hash(line));
        }
        record += &format!(" LO={}", piece_hash(&self.always_footer));
        record
    }

    /// What a resumed session holding the fixed part `held` records (a
    /// [`Brief::fixed_record`], or a bare stable hash from before pieces
    /// were recorded) is sent of this brief's: nothing when it is the
    /// same; the whole fixed part when only the bare hash was recorded;
    /// else each piece that changed, in the fixed part's order, under its
    /// own heading: a part whole, or for the `always` lessons those added
    /// and changed with their text and those gone by id (D-1078-1).
    pub fn fixed_changes(&self, held: &str) -> String {
        let mut words = held.split(' ');
        if words.next() == Some(self.stable_hash().as_str()) {
            return String::new();
        }
        let mut parts = std::collections::BTreeMap::new();
        let mut lessons = std::collections::BTreeMap::new();
        let mut footer = None;
        for word in words {
            let Some((key, hash)) = word.split_once('=') else {
                continue;
            };
            if key == "LO" {
                footer = Some(hash);
            } else if let Some(n) = key
                .strip_prefix("part")
                .and_then(|n| n.parse::<usize>().ok())
            {
                parts.insert(n, hash);
            } else if let Some(id) = key.strip_prefix("L-").and_then(|id| id.parse::<i64>().ok()) {
                lessons.insert(id, hash);
            }
        }
        let text = self.text();
        let whole = || {
            format!(
                "The fixed part of your brief changed. It replaces the earlier one:\n\n\
                 {FIXED_OPEN}{}{FIXED_CLOSE}",
                &text[..self.stable_bytes]
            )
        };
        if parts.is_empty() {
            return whole();
        }
        let mut pieces = String::new();
        for (index, part) in self.fixed_parts().iter().enumerate() {
            if parts.get(&(index + 1)) == Some(&piece_hash(&part.text).as_str()) {
                continue;
            }
            match part.name {
                ALWAYS_PART => pieces += &always_changes(self, part, &lessons, footer),
                _ => pieces += &part.text,
            }
        }
        if pieces.is_empty() {
            return whole();
        }
        format!(
            "The fixed part of your brief changed. Each piece below replaces the earlier one; \
             the rest of it stands as you hold it:\n\n{FIXED_OPEN}{pieces}{FIXED_CLOSE}"
        )
    }
}

/// Part 3's name.
pub(super) const ALWAYS_PART: &str = "Lessons, always";

/// What changed in part 3 since a session recorded `held`, each lesson's
/// hash by id, and `footer`, the hash of its left-out line: the lessons
/// added and changed, each with its line, those the budget now cuts, those
/// retired or no longer always, then the left-out line when it changed. The
/// part whole when nothing above accounts for the change.
fn always_changes(
    brief: &Brief,
    part: &Part,
    held: &std::collections::BTreeMap<i64, &str>,
    footer: Option<&str>,
) -> String {
    let mut added = String::new();
    let mut changed = String::new();
    for (id, line) in &brief.always_lines {
        match held.get(id) {
            None => added += line,
            Some(hash) if *hash != piece_hash(line) => changed += line,
            Some(_) => {}
        }
    }
    let (mut cut, mut gone) = (Vec::new(), Vec::new());
    for id in held
        .keys()
        .filter(|id| !brief.always_lines.iter().any(|(now, _)| now == *id))
    {
        let name = format!("L-{id}");
        if brief.always_cut.contains(id) {
            cut.push(name);
        } else {
            gone.push(name);
        }
    }
    let footer_changed = footer != Some(piece_hash(&brief.always_footer).as_str());
    if added.is_empty() && changed.is_empty() && gone.is_empty() && cut.is_empty() {
        return part.text.clone();
    }
    let mut text = heading(&format!("{ALWAYS_PART}: what changed"));
    if !added.is_empty() {
        text += &format!("Added:\n{added}");
    }
    if !changed.is_empty() {
        text += &format!("Changed, each now reading:\n{changed}");
    }
    if !cut.is_empty() {
        text += &format!(
            "Still always, but left out by the budget now: {}\n",
            cut.join(", ")
        );
    }
    if !gone.is_empty() {
        text += &format!("Retired or no longer always: {}\n", gone.join(", "));
    }
    if footer_changed {
        match brief.always_footer.as_str() {
            "" => text += "No always lessons are left out now.\n",
            line => text += line,
        }
    }
    text + "\n"
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A fixed piece's hash in a session's record: 16 hex of its SHA-256.
fn piece_hash(text: &str) -> String {
    sha256_hex(text.as_bytes())[..16].to_string()
}
