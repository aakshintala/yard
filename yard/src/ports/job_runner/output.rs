//! Secret removal at job-output boundaries. Raw output exists only in memory;
//! checks drain both pipes before saving, so write boundaries cannot split a
//! match. JSON is scrubbed as decoded strings, never by editing serialized JSON.
//! Posts and GitHub keep their existing policy in this slice.

use std::io::{self, Read, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::session_log::{self, LogRules};

static INVENTORY: OnceLock<Vec<String>> = OnceLock::new();

/// The runner sends its inventory through a pipe, not argv, an order or a log.
pub(super) fn receive_inventory() -> io::Result<()> {
    let secrets: Vec<String> = serde_json::from_reader(io::stdin())
        .map_err(|_| io::Error::other("could not read output secret inventory"))?;
    let _ = INVENTORY.set(secrets);
    Ok(())
}

/// The launcher's inventory stays in memory for the session and handoff scrubbers.
pub(super) fn inventory() -> impl Iterator<Item = String> {
    INVENTORY.get().into_iter().flatten().cloned()
}

pub(super) struct Redactor(session_log::Redactor);

impl Redactor {
    pub(super) fn new(extra: impl IntoIterator<Item = String>) -> io::Result<Self> {
        let env: Vec<_> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        let mut secrets =
            session_log::secret_values(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        secrets.extend(INVENTORY.get().into_iter().flatten().cloned());
        secrets.extend(extra);
        secrets.retain(|s| s.len() >= 8);
        let rules = LogRules {
            remove: vec![r"yard_[a-z]+_[a-z2-7]{52}".to_string()],
            ..LogRules::default()
        };
        session_log::Redactor::new(&rules, secrets, None)
            .map(Self)
            .map_err(|_| io::Error::other(crate::values::redact::RemoverFailed))
    }

    pub(super) fn text(&self, text: &str) -> String {
        // Forms can be JSON embedded in a text result. Decode whole JSON first
        // so a quoted or multiline exact value cannot break its syntax.
        if let Ok(mut value @ (Value::Object(_) | Value::Array(_))) =
            serde_json::from_str::<Value>(text)
        {
            let original = value.clone();
            self.value(&mut value);
            if value == original {
                return text.to_string();
            }
            let ending = if text.ends_with('\n') { "\n" } else { "" };
            return format!("{value}{ending}");
        }
        let lines: Vec<_> = text.lines().collect();
        if lines.len() > 1
            && lines
                .iter()
                .all(|line| serde_json::from_str::<Value>(line).is_ok())
        {
            let mut saved = lines
                .iter()
                .map(|line| self.text(line))
                .collect::<Vec<_>>()
                .join("\n");
            if text.ends_with('\n') {
                saved.push('\n');
            }
            return saved;
        }
        self.0.remove_output(text)
    }

    pub(super) fn value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.text(text),
            Value::Number(number) => {
                let text = number.to_string();
                let scrubbed = self.0.remove_output(&text);
                if scrubbed != text {
                    *value = Value::String(scrubbed);
                }
            }
            Value::Array(values) => values.iter_mut().for_each(|v| self.value(v)),
            Value::Object(values) => {
                let old = std::mem::take(values);
                for (key, mut value) in old {
                    self.value(&mut value);
                    values.insert(self.0.remove_output(&key), value);
                }
            }
            _ => {}
        }
    }

    /// Drain even over the cap, without saving an unredacted prefix. A partial
    /// prefix might itself be part of a longer exact secret. Keep memory bounded.
    pub(super) fn save(
        &self,
        mut input: impl Read,
        mut output: impl Write,
        finished: Option<&AtomicBool>,
    ) -> io::Result<()> {
        const MAX: usize = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        let mut chunk = [0; 8192];
        let mut overflow = false;
        let mut draining_since = None;
        loop {
            if finished.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                let since = draining_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(1) {
                    return output.write_all(
                        b"yard: output omitted: pipe remained open after command cleanup\n",
                    );
                }
            }
            let n = match input.read(&mut chunk) {
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if draining_since.is_some() {
                        return output.write_all(
                            b"yard: output omitted: pipe remained open after command cleanup\n",
                        );
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if n == 0 {
                break;
            }
            if !overflow && bytes.len() + n <= MAX {
                bytes.extend_from_slice(&chunk[..n]);
            } else {
                overflow = true;
                bytes.clear();
            }
        }
        if overflow {
            output.write_all(b"yard: output omitted: exceeded the 16 MiB secret-removal buffer\n")
        } else {
            output.write_all(self.text(&String::from_utf8_lossy(&bytes)).as_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_forms_keep_structure_and_diagnostics_without_known_values() {
        let r = Redactor::new(["made-up\npassword\"value".into(), "short".into()]).unwrap();
        let input = serde_json::json!({"check": "example FAILED", "nested": [{"message": "made-up\npassword\"value", "ordinary": "short"}]});
        let saved = r.text(&input.to_string());
        let value: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(value["check"], "example FAILED");
        assert_eq!(value["nested"][0]["message"], "[secret removed]");
        assert_eq!(value["nested"][0]["ordinary"], "short");
    }

    #[test]
    fn numeric_secrets_are_removed_from_text_strings_and_json_numbers() {
        let r = Redactor::new(["1234567890".into()]).unwrap();
        assert_eq!(r.text("1234567890\n"), "[secret removed]\n");
        assert_eq!(
            r.text("1234567890\n1234567890\n"),
            "[secret removed]\n[secret removed]\n"
        );
        let input = r#"{"pin":"1234567890","number":1234567890,"count":42,"nested":[1234567890]}"#;
        let saved = r.text(input);
        let decoded: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            decoded,
            serde_json::json!({"pin":"[secret removed]", "number":"[secret removed]", "count":42, "nested":["[secret removed]"]})
        );
        assert!(!saved.contains("1234567890"), "{saved}");
    }

    #[test]
    fn secrets_split_at_every_byte_are_removed_without_losing_the_failure() {
        struct OneByte<'a>(&'a [u8]);
        impl Read for OneByte<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.read(&mut buf[..1])
            }
        }
        let r = Redactor::new(["known-password-value".into()]).unwrap();
        let text = "example FAILED: known-password-value ghs_abcdefghijklmnopqrstuvwxyz1234567890\n-----BEGIN PRIVATE KEY-----\nmade-up-key\n-----END PRIVATE KEY-----\n";
        let mut saved = Vec::new();
        r.save(OneByte(text.as_bytes()), &mut saved, None).unwrap();
        assert_eq!(
            String::from_utf8(saved).unwrap(),
            "example FAILED: [secret removed] [secret removed]\n[secret removed]\n"
        );
    }

    #[test]
    fn an_open_pipe_after_cleanup_does_not_stop_the_job_or_save_partial_secrets() {
        struct OpenPipe;
        impl Read for OpenPipe {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
        }
        let r = Redactor::new([]).unwrap();
        let mut saved = Vec::new();
        r.save(OpenPipe, &mut saved, Some(&AtomicBool::new(true)))
            .unwrap();
        assert_eq!(
            String::from_utf8(saved).unwrap(),
            "yard: output omitted: pipe remained open after command cleanup\n"
        );
    }

    #[test]
    fn oversized_output_is_drained_without_saving_a_secret_prefix() {
        let r = Redactor::new([]).unwrap();
        let input = io::repeat(b'x').take(16 * 1024 * 1024 + 1);
        let mut saved = Vec::new();
        r.save(input, &mut saved, None).unwrap();
        assert_eq!(
            String::from_utf8(saved).unwrap(),
            "yard: output omitted: exceeded the 16 MiB secret-removal buffer\n"
        );
    }
}
