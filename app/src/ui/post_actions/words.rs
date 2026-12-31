//! Text used for quoting, sharing and forwarding posts.

/// The most a quote takes of the box, in bytes.
const QUOTE_CAP: usize = 2000;

/// `words` as a Markdown quote: each line after `> `, then an empty line. Over 2,000 bytes it
/// is cut at the last line end that leaves room for `> …`, else at the last whole character.
pub(crate) fn quote(words: &str) -> String {
    let mut out = String::new();
    for line in words.trim_end_matches('\n').lines() {
        let next = format!("> {line}\n");
        if out.len() + next.len() + "> …\n".len() > QUOTE_CAP {
            if out.is_empty() {
                let room = QUOTE_CAP - "> …\n".len() - 3;
                let mut end = room.min(next.len() - 1);
                while !next.is_char_boundary(end) {
                    end -= 1;
                }
                out.push_str(&next[..end]);
                out.push('\n');
            }
            out.push_str("> …\n");
            break;
        }
        out.push_str(&next);
    }
    out.push('\n');
    out
}

/// What Share… hands the system: the words whole as a quote, then who said them and where. The
/// 2,000 bytes `quote` takes are the reply box's limit, not the share sheet's.
pub(crate) fn share_text(words: &str, name: &str, place: &str) -> String {
    let mut out = String::new();
    for line in words.trim_end_matches('\n').lines() {
        out.push_str(&format!("> {line}\n"));
    }
    format!("{out}\n— {name}, in {place}")
}

/// A post's address in the console.
pub(crate) fn link(origin: &str, thread: u64, post: u64) -> String {
    format!("{origin}/#inbox/topic/{thread}/post/{post}")
}

/// The box Forward fills: the quote, an empty line, and the line that links the original.
pub(crate) fn forwarded(quote: &str, name: &str, place: &str, link: &str) -> String {
    format!("{quote}[Forwarded from {name} in {place}]({link})")
}
