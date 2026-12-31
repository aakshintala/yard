//! Passive environment hints supplied to storage by configured assembly.

use serde::Deserialize;

/// One `[[repos."<owner>/<name>".environment_hints]]` entry: `hint` is added
/// to the `seen` of a park whose text holds `pattern`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentHint {
    #[serde(deserialize_with = "not_empty")]
    pub pattern: String,
    #[serde(deserialize_with = "not_empty")]
    pub hint: String,
}

/// The hints whose pattern is a case-sensitive substring of the original text,
/// in input order.
pub fn environment_hints<'a>(hints: &'a [EnvironmentHint], text: &str) -> Vec<&'a str> {
    hints
        .iter()
        .filter(|hint| text.contains(&hint.pattern))
        .map(|hint| hint.hint.as_str())
        .collect()
}

fn not_empty<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    use serde::de::Error;
    match String::deserialize(deserializer)? {
        text if text.is_empty() => Err(D::Error::custom(
            "an environment hint's pattern and hint may not be empty",
        )),
        text => Ok(text),
    }
}
