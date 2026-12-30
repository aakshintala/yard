//! Local account-runner policy files. Remote targets use administrator bundles.

use super::*;

/// Write the session's policy files under `folder` and name them in `order`,
/// in place of the text it carried: the role reads them there and cannot
/// change them. Returns their folder; `None` for a harness that takes no
/// such file, whose order keeps the text.
pub(super) fn policy_files(
    folder: &Path,
    key: &str,
    order: &mut Order,
) -> Result<Option<PathBuf>, PortError> {
    let claude = harness::Driver::Claude;
    if order
        .harness
        .as_ref()
        .and_then(|picked| harness::Driver::named(&picked.name))
        != Some(claude)
    {
        return Ok(None);
    }
    let all = folder.join(POLICY);
    let own = all.join(key);
    let io = |path: &Path, error: std::io::Error| failed(format!("{}: {error}", path.display()));
    fs::create_dir_all(&own).map_err(|error| io(&own, error))?;
    // Whatever `yardd`'s umask. Who can reach the folder at all is up to the
    // folders above it, `yardd`'s own.
    for dir in [&all, &own] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))
            .map_err(|error| io(dir, error))?;
    }
    let write = |name: &str, text: &str| {
        let path = own.join(name);
        fs::write(&path, text)
            .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o644)))
            .map_err(|error| io(&path, error))?;
        Ok::<_, PortError>(path)
    };
    // The role's hooks are project settings when `yardd` runs the session,
    // read from its working directory; here that is the role's to write.
    let hooks = folder.join(crate::activations::HOOK_SETTINGS);
    let hooks = match fs::read_to_string(&hooks) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(io(&hooks, error)),
    };
    let mut settings = serde_json::Map::new();
    for text in [hooks, order.auto_mode_settings.take()]
        .into_iter()
        .flatten()
    {
        match serde_json::from_str(&text) {
            Ok(Value::Object(more)) => settings.extend(more),
            _ => return Err(failed(format!("job {key}: its settings are no object"))),
        }
    }
    let settings = builtin::settings_text(
        &Value::Object(settings).to_string(),
        order.session_keep_days,
    )
    .map_err(|error| failed(format!("job {key}: {error}")))?;
    order.policy = Some(PolicyFiles {
        settings: Some(write("settings.json", &settings)?),
        system: match order.system.take() {
            Some(text) => Some(write("system.md", &text)?),
            None => None,
        },
    });
    Ok(Some(own))
}
