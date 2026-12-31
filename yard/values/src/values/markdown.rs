//! Shared pure ticket markdown section readers.
/// Body text before `## Done when`, or none when blank.
pub fn intro(body: &str) -> Option<String> {
    let text: Vec<&str> = body
        .lines()
        .take_while(|line| {
            !line
                .trim()
                .strip_prefix("## ")
                .is_some_and(|title| title.trim().eq_ignore_ascii_case("done when"))
        })
        .collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}
/// Text under a named level-two heading, up to the next heading at that level or above.
pub fn section(body: &str, name: &str) -> Option<String> {
    let mut lines = body.lines();
    lines.by_ref().find(|line| {
        line.trim()
            .strip_prefix("## ")
            .is_some_and(|title| title.trim().eq_ignore_ascii_case(name))
    })?;
    let text: Vec<&str> = lines.take_while(|line| heading(line).is_none()).collect();
    Some(text.join("\n").trim().to_string())
}
/// A first- or second-level Markdown heading behind at most three spaces.
pub fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    let opens = text.starts_with("# ") || text.starts_with("## ");
    (opens && line.len() - text.len() <= 3).then_some(text)
}
