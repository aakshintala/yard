//! `GET /api/direct/{role}`.

pub const DIRECT: &[(&str, &str)] = &[
    ("coordinator", fixture!("direct/coordinator.json")),
    ("design", fixture!("direct/design.json")),
    ("flywheel", fixture!("direct/flywheel.json")),
    ("surveyor", fixture!("direct/surveyor.json")),
    ("switchyard", fixture!("direct/switchyard.json")),
];

pub fn serve(path: &str) -> Option<&'static str> {
    let role = path.strip_prefix("/api/direct/")?;
    DIRECT
        .iter()
        .find(|(r, _)| *r == role)
        .map(|(_, body)| *body)
}
