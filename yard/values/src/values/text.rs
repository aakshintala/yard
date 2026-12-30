//! Shared exact text, enum-word and local-time formatting below callers.
use crate::values::ids::Timestamp;

/// Escapes post heads and fixed-part markers in untrusted brief text.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let bare = line.trim_start();
        let marker = [FIXED_OPEN, FIXED_CLOSE]
            .map(str::trim_end)
            .into_iter()
            .find(|marker| bare.starts_with(marker));
        if let Some(marker) = marker {
            // Both ends escaped, so no copy of the marker is left in the
            // text, not even after the backslash.
            let at = line.len() - bare.len();
            out.push_str(&line[..at]);
            out.push('\\');
            out.push_str(&marker[..marker.len() - 1]);
            out.push_str("\\>");
            out.push_str(&bare[marker.len()..]);
            continue;
        }
        if line.starts_with("### P-") {
            out.push('\\');
        }
        out.push_str(line);
    }
    out
}

/// A level-two heading followed by a blank line.
pub fn heading(name: &str) -> String {
    format!("## {name}\n\n")
}

/// Cuts at a character boundary with ` [cut]`, preserving the existing byte-budget form.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mark = " [cut]";
    let mut end = max.saturating_sub(mark.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{mark}", &text[..end])
}
pub const FIXED_OPEN: &str = "<yard-fixed>\n";
pub const FIXED_CLOSE: &str = "</yard-fixed>\n\n";
/// The word a snake_case enum serializes to; other JSON values use their JSON text.
pub fn word<T: serde::Serialize>(value: &T) -> Result<String, serde_json::Error> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(word) => Ok(word),
        other => Ok(other.to_string()),
    }
}
/// The process time zone at this instant, shared with local-time input conversion.
pub fn local(at: Timestamp) -> libc::tm {
    let secs = at.0.div_euclid(1000) as libc::time_t;
    // SAFETY: `localtime_r` writes only the `tm` it is given, and both
    // pointers are valid for the call.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    }
}
/// Local text time, seconds dropped; the zone name distinguishes repeated hours.
pub fn shown_at(at: Timestamp) -> String {
    let tm = local(at);
    let zone = match tm.tm_zone.is_null() {
        true => String::new(),
        // SAFETY: a `tm_zone` that `localtime_r` set points to a
        // NUL-terminated name the C library keeps.
        false => unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) }
            .to_string_lossy()
            .into_owned(),
    };
    let hour = match tm.tm_hour % 12 {
        0 => 12,
        hour => hour,
    };
    let half = if tm.tm_hour < 12 { "am" } else { "pm" };
    format!(
        "{:04}-{:02}-{:02} {hour}:{:02} {half} {zone}",
        i64::from(tm.tm_year) + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_min,
    )
}
pub use shown_at as when;
