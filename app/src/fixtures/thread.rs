//! `GET /api/topics/{id}`.

pub const THREADS: &[(u64, &str)] = &[
    (1, fixture!("threads/1.json")),
    (10, fixture!("threads/10.json")),
    (30, fixture!("threads/30.json")),
    (40, fixture!("threads/40.json")),
    (50, fixture!("threads/50.json")),
    (55, fixture!("threads/55.json")),
    (58, fixture!("threads/58.json")),
    (60, fixture!("threads/60.json")),
    (70, fixture!("threads/70.json")),
    (75, fixture!("threads/75.json")),
    (80, fixture!("threads/80.json")),
    (85, fixture!("threads/85.json")),
    (90, fixture!("threads/90.json")),
    (100, fixture!("threads/100.json")),
    (102, fixture!("threads/102.json")),
    (104, fixture!("threads/104.json")),
];

pub fn serve(path: &str) -> Option<&'static str> {
    let (id, query) = match path.strip_prefix("/api/topics/")?.split_once("?q=") {
        Some((id, q)) => (id, Some(q)),
        None => (path.strip_prefix("/api/topics/")?, None),
    };
    let id = id.parse::<u64>().ok()?;
    let body = THREADS
        .iter()
        .find(|(t, _)| *t == id)
        .map(|(_, body)| *body)?;
    match query {
        None => Some(body),
        Some(q) => Some(Box::leak(matching(body, q).into_boxed_str())),
    }
}

/// The thread with `matches`: each post that is not an event and holds every word of `q`, an
/// escaped query, ignoring case. The console's own index is ruled by ticket 41.
fn matching(body: &str, q: &str) -> String {
    let words: Vec<String> = q
        .split("%20")
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut thread: serde_json::Value = serde_json::from_str(body).expect("the fixture is JSON");
    let matches: Vec<serde_json::Value> = thread["posts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["kind"] != "event")
        .filter(|p| {
            let text = p["text"].as_str().unwrap_or_default().to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        })
        .map(|p| p["id"].clone())
        .collect();
    thread["matches"] = matches.into();
    thread.to_string()
}
