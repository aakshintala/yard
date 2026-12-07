//! `GET /api/topics/{id}`.

pub const THREADS: &[(u64, &str)] = &[
    (1, fixture!("threads/1.json")),
    (10, fixture!("threads/10.json")),
    (30, fixture!("threads/30.json")),
    (50, fixture!("threads/50.json")),
    (55, fixture!("threads/55.json")),
    (58, fixture!("threads/58.json")),
    (60, fixture!("threads/60.json")),
    (70, fixture!("threads/70.json")),
    (75, fixture!("threads/75.json")),
    (80, fixture!("threads/80.json")),
    (85, fixture!("threads/85.json")),
    (90, fixture!("threads/90.json")),
];

pub fn serve(path: &str) -> Option<&'static str> {
    let id = path.strip_prefix("/api/topics/")?.parse::<u64>().ok()?;
    THREADS.iter().find(|(t, _)| *t == id).map(|(_, body)| *body)
}
