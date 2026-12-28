//! `GET /api/roles` and `GET /api/roles/{name}`.

pub(crate) const ROLES: &[(&str, &str)] = &[
    ("flywheel", fixture!("roles/flywheel.json")),
    ("surveyor", fixture!("roles/surveyor.json")),
    ("switchyard", fixture!("roles/switchyard.json")),
];

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    if path == "/api/roles" {
        return Some(fixture!("roles.json"));
    }
    let role = path.strip_prefix("/api/roles/")?;
    ROLES
        .iter()
        .find(|(r, _)| *r == role)
        .map(|(_, body)| *body)
}
