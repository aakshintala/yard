//! Pure model-entry name parsing shared by picks and storage.

/// The model id of an entry's name, `<model>[:<effort>]`, effort left out.
pub fn model_id(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((id, "low" | "medium" | "high" | "xhigh" | "max")) => id,
        _ => name,
    }
}
