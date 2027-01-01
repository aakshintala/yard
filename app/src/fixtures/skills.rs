//! The console's skills pack index fixture, and the text of one of its skills.

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    match path {
        "/api/skills" => Some(fixture!("skills.json")),
        "/api/skills/diagnose/text" => Some(fixture!("skill_text.json")),
        _ => None,
    }
}
