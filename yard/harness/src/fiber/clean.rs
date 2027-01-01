//! What a role's Fiber home may hold, checked before every start or resume
//! of a role and by `yard doctor` (`docs/design/harness/tools.md`, "A role on
//! Fiber"). The lists here are allow lists: anything not on them is refused
//! by name, and so is anything that can't be read. A login is only seen to be
//! there: its file is never opened and its label never named, since a label
//! may be a person's address. Edited for what may be there, and its messages.

use std::fs::{self, FileType};
use std::io::ErrorKind;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

type Object = Map<String, Value>;

/// What Fiber itself writes at the top of its home: its settings, hub and
/// session state, and the two folders checked further below.
const HOME_FILES: [&str; 5] = [
    "config.json",
    "config.json.lock",
    "layout",
    "recent.jsonl",
    "rules",
];
const HOME_DIRS: [&str; 9] = [
    "cache",
    "crashes",
    "credentials",
    "detached",
    "extensions",
    "locks",
    "logs",
    "projects",
    "run",
];
/// Session state in `projects/<key>`. Its rules, settings and instructions
/// are not on the list.
const PROJECT_FILES: [&str; 2] = ["history.jsonl", "legacy-key"];
const PROJECT_DIRS: [&str; 3] = ["sessions", "worktrees", "protected-paths"];
const PROTECTED_FILES: [&str; 3] = ["active.lock", "baseline.json", "baseline.lock"];
/// A provider extension's own parts; `skills` and `prompts` would add to
/// what the session is told.
const EXTENSION_FILES: [&str; 2] = ["extension.json", ".fiber.json"];
const EXTENSION_DIRS: [&str; 2] = ["providers", "tests"];
/// Fiber's own provider extensions, by the name in their `extension.json`.
const PROVIDER_EXTENSIONS: &str = "github.com/aakshintala/fiber/providers/";
/// The most of a settings file that is read.
const MAX_JSON: u64 = 1024 * 1024;

/// Refuse a role's start on `model` (`<provider>/<id>`) unless the Fiber home
/// in `home` holds only what the role needs, its login and its hub among it.
pub(super) fn check(home: &Path, model: &str) -> Result<(), String> {
    let provider = match super::model_reference(model).split_once('/') {
        Some((provider, _)) if !provider.is_empty() => provider,
        _ => return Err(format!("Fiber model {model:?} names no provider")),
    };
    let fiber = home.join(".fiber");
    no_skills(&home.join(".agents/skills"))?;
    only(&fiber, &HOME_FILES, &HOME_DIRS)?;
    let rules = fiber.join("rules");
    if kind(&rules)?.is_some() {
        let expected = super::rules::content();
        let size = fs::metadata(&rules)
            .map_err(|e| unreadable(&rules, e))?
            .len();
        if size != expected.len() as u64
            || fs::read(&rules).map_err(|e| unreadable(&rules, e))? != expected.as_bytes()
        {
            return Err(not_allowed(&rules));
        }
    }
    projects(&fiber.join("projects"))?;
    settings(&fiber.join("config.json"), provider)?;
    let login = extension(&fiber.join("extensions"), provider)?;
    signed_in(&fiber.join("credentials"), provider, &login)?;
    let hub = fiber.join("run/hub");
    match kind(&hub)? {
        Some(kind) if kind.is_socket() => Ok(()),
        Some(_) => Err(not_allowed(&hub)),
        None => Err(format!(
            "no Fiber hub runs in the role's own home: {} is missing",
            hub.display()
        )),
    }
}

fn not_allowed(path: &Path) -> String {
    format!(
        "the role's Fiber home may not hold {}: only what Fiber needs to run may be there",
        path.display()
    )
}

fn unreadable(path: &Path, why: impl std::fmt::Display) -> String {
    format!(
        "cannot check the role's Fiber home: {}: {why}",
        path.display()
    )
}

/// The kind of what is at `path` itself, a link not followed; `None` when
/// nothing is.
fn kind(path: &Path) -> Result<Option<FileType>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(path, e)),
    }
}

/// What the folder `path` holds, by name.
fn entries(path: &Path) -> Result<Vec<(String, PathBuf, FileType)>, String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(path).map_err(|e| unreadable(path, e))? {
        let entry = entry.map_err(|e| unreadable(path, e))?;
        let kind = entry
            .file_type()
            .map_err(|e| unreadable(&entry.path(), e))?;
        // A name that is not UTF-8 is on no list.
        let name = entry.file_name().to_string_lossy().into_owned();
        found.push((name, entry.path(), kind));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// Refuse anything in the folder `path` but these files and folders.
fn only(path: &Path, files: &[&str], dirs: &[&str]) -> Result<(), String> {
    match kind(path)? {
        Some(kind) if !kind.is_dir() => return Err(not_allowed(path)),
        _ => {}
    }
    for (name, path, kind) in entries(path)? {
        let name = name.as_str();
        if !(kind.is_file() && files.contains(&name) || kind.is_dir() && dirs.contains(&name)) {
            return Err(not_allowed(&path));
        }
    }
    Ok(())
}

/// Fiber loads skills from `~/.agents/skills` too.
fn no_skills(path: &Path) -> Result<(), String> {
    match kind(path)? {
        None => Ok(()),
        Some(kind) if kind.is_dir() => match entries(path)?.first() {
            Some((_, skill, _)) => Err(not_allowed(skill)),
            None => Ok(()),
        },
        Some(_) => Err(not_allowed(path)),
    }
}

fn projects(path: &Path) -> Result<(), String> {
    if kind(path)?.is_none() {
        return Ok(());
    }
    for (_, project, project_kind) in entries(path)? {
        if !project_kind.is_dir() {
            return Err(not_allowed(&project));
        }
        only(&project, &PROJECT_FILES, &PROJECT_DIRS)?;
        let protected = project.join("protected-paths");
        if kind(&protected)?.is_some() {
            only(&protected, &PROTECTED_FILES, &[])?;
        }
    }
    Ok(())
}

/// The JSON object in the file `path`; `None` when there is no such file.
fn object(path: &Path) -> Result<Option<Object>, String> {
    match kind(path)? {
        None => return Ok(None),
        Some(kind) if !kind.is_file() => return Err(not_allowed(path)),
        Some(_) => {}
    }
    let size = fs::metadata(path).map_err(|e| unreadable(path, e))?.len();
    if size > MAX_JSON {
        return Err(unreadable(path, "it is over 1 MiB"));
    }
    let text = fs::read(path).map_err(|e| unreadable(path, e))?;
    // The parser's own words could quote the file.
    match serde_json::from_slice(&text) {
        Ok(Value::Object(object)) => Ok(Some(object)),
        _ => Err(unreadable(path, "it is not a JSON object")),
    }
}

/// Refuse any setting but the reviewer's and sandbox's own switches, both on,
/// the reviewer's model and rules, and which login and reviewer model the
/// role's provider uses. A refusal names the setting, never its value.
fn settings(path: &Path, provider: &str) -> Result<(), String> {
    let Some(config) = object(path)? else {
        return Ok(());
    };
    let refuse = |setting: &str| {
        Err(format!(
            "the role's Fiber config.json may not set {setting}"
        ))
    };
    for (section, value) in &config {
        let Some(keys) = value.as_object().filter(|keys| !keys.is_empty()) else {
            return refuse(section);
        };
        for (key, value) in keys {
            let setting = format!("{section}.{key}");
            match (section.as_str(), key.as_str()) {
                ("reviewer" | "sandbox", "enabled") => {
                    if value != &Value::Bool(true) {
                        return Err(format!(
                            "the role's Fiber config.json turns the {section} off: \
                             {setting} must be true"
                        ));
                    }
                }
                ("reviewer", "model" | "context") => {}
                ("providers", name) if name == provider => {
                    let Some(keys) = value.as_object() else {
                        return refuse(&setting);
                    };
                    let extra =
                        |key: &&String| !matches!(key.as_str(), "credential" | "reviewer_model");
                    if let Some(key) = keys.keys().find(extra) {
                        return refuse(&format!("{setting}.{key}"));
                    }
                }
                ("mcp", "servers") => {
                    let server = value.as_object().and_then(|servers| servers.keys().next());
                    return refuse(&match server {
                        Some(name) => format!("{setting}.{name} (an MCP server)"),
                        None => setting,
                    });
                }
                _ => return refuse(&setting),
            }
        }
    }
    Ok(())
}

/// Refuse any extension but Fiber's own one that serves `provider`, which
/// must be there. The answer is the name its login is kept under.
fn extension(path: &Path, provider: &str) -> Result<String, String> {
    let mut login = None;
    let found = match kind(path)? {
        Some(_) => entries(path)?,
        None => Vec::new(),
    };
    for (name, path, kind) in found {
        if name == ".lock" && kind.is_file() {
            continue;
        }
        if !kind.is_dir() {
            return Err(not_allowed(&path));
        }
        let about = object(&path.join("extension.json"))?.unwrap_or_default();
        let serves = about
            .get("providers")
            .is_some_and(|providers| providers.get(provider).is_some());
        let own = about.get("name").and_then(Value::as_str)
            == Some(format!("{PROVIDER_EXTENSIONS}{name}").as_str());
        if !serves || !own {
            return Err(not_allowed(&path));
        }
        only(&path, &EXTENSION_FILES, &EXTENSION_DIRS)?;
        let its = object(&path.join(format!("providers/{provider}.json")))?.unwrap_or_default();
        login = Some(match its.get("credential_name") {
            Some(name) => name.as_str().unwrap_or_default().to_string(),
            None => provider.to_string(),
        });
    }
    login.ok_or_else(|| {
        format!(
            "the role's Fiber home lacks the extension for the provider {provider}: \
             none in {} serves it",
            path.display()
        )
    })
}

/// Refuse any login but the one named `login`, which must be there.
fn signed_in(path: &Path, provider: &str, login: &str) -> Result<(), String> {
    let mut found = false;
    if kind(path)?.is_some() {
        only(path, &[], &[login])?;
        let own = path.join(login);
        if kind(&own)?.is_some() {
            found = entries(&own)?.iter().any(|(_, _, kind)| kind.is_file());
        }
    }
    match found {
        true => Ok(()),
        false => Err(format!(
            "no Fiber login for {provider} in the role's own home"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    const MODEL: &str = "fiber/opencode-go/m";

    /// A clean home at a short path, for the socket's sake, removed on drop.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let home = Home(PathBuf::from(format!(
                "/tmp/yc-{}-{name}",
                std::process::id()
            )));
            let _ = fs::remove_dir_all(&home.0);
            home.write(
                ".fiber/extensions/opencode/extension.json",
                r#"{"name":"github.com/aakshintala/fiber/providers/opencode",
                    "providers":{"opencode-go":[],"opencode-zen":[]}}"#,
            );
            home.write(
                ".fiber/extensions/opencode/providers/opencode-go.json",
                r#"{"credential_name":"opencode"}"#,
            );
            home.write(".fiber/extensions/.lock", "");
            home.write(".fiber/credentials/opencode/label", "secret");
            home.write(".fiber/projects/p/sessions/s/log", "");
            home.write(".fiber/layout", "1");
            fs::create_dir_all(home.0.join(".fiber/run")).unwrap();
            UnixListener::bind(home.0.join(".fiber/run/hub")).unwrap();
            home
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn refusal(&self) -> String {
            check(&self.0, MODEL).unwrap_err()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn concurrent_checks_and_rule_installs_do_not_refuse_each_other() {
        let home = Home::new("concurrent-rules");
        std::thread::scope(|scope| {
            for _ in 0..6 {
                let path = &home.0;
                scope.spawn(move || {
                    for _ in 0..100 {
                        check(path, MODEL).unwrap();
                        super::super::rules::install(path).unwrap();
                    }
                });
            }
        });
    }

    #[test]
    fn a_check_during_an_install_does_not_refuse_its_temporary_file() {
        let home = Home::new("mid-install");
        let mut seen = None;
        super::super::rules::install_with(
            &home.0,
            &mut || ".yard-rules-1-0".to_string(),
            &mut || seen = Some(check(&home.0, MODEL)),
        )
        .unwrap();
        assert_eq!(seen, Some(Ok(())));
    }

    #[test]
    fn a_leftover_temporary_name_is_skipped_and_kept() {
        let home = Home::new("leftover");
        home.write(".yard-rules-1-0", "left by a crashed start");
        let mut names = [".yard-rules-1-0", ".yard-rules-1-1"].into_iter();
        super::super::rules::install_with(
            &home.0,
            &mut || names.next().unwrap().to_string(),
            &mut || {},
        )
        .unwrap();
        let leftover = fs::read_to_string(home.0.join(".yard-rules-1-0")).unwrap();
        assert_eq!(leftover, "left by a crashed start");
        assert_eq!(check(&home.0, MODEL), Ok(()));
    }

    #[test]
    fn only_yards_exact_global_rules_are_accepted() {
        let home = Home::new("yard-rules");
        super::super::rules::install(&home.0).unwrap();
        assert_eq!(check(&home.0, MODEL), Ok(()));
        let path = home.0.join(".fiber/rules");
        let expected = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{expected}{{}}\n")).unwrap();
        assert_eq!(home.refusal(), not_allowed(&path));
        fs::write(&path, "changed").unwrap();
        assert_eq!(home.refusal(), not_allowed(&path));
        fs::write(&path, expected).unwrap();
        home.write(".fiber/projects/p/rules", "{}");
        assert_eq!(
            home.refusal(),
            not_allowed(&home.0.join(".fiber/projects/p/rules"))
        );
    }

    #[test]
    fn a_clean_home_is_accepted_and_anything_else_in_it_is_named() {
        let home = Home::new("items");
        assert_eq!(check(&home.0, MODEL), Ok(()));
        for (item, named) in [
            (".fiber/AGENTS.md", ""),
            (".fiber/CLAUDE.md", ""),
            (".fiber/SYSTEM.md", ""),
            (".fiber/APPEND_SYSTEM.md", ""),
            (".fiber/rules", ""),
            (".fiber/.yard-rules-1-0", ""),
            (".fiber/skills/review/SKILL.md", ".fiber/skills"),
            (".fiber/docs/skills/review/SKILL.md", ".fiber/docs"),
            (".agents/skills/review/SKILL.md", ".agents/skills/review"),
            (".fiber/config/hooks.json", ".fiber/config"),
            (".fiber/projects/p/rules", ""),
            (".fiber/projects/p/config.json", ""),
            (".fiber/projects/p/SYSTEM.md", ""),
            (".fiber/projects/p/APPEND_SYSTEM.md", ""),
            (
                ".fiber/extensions/hooks/extension.json",
                ".fiber/extensions/hooks",
            ),
            (
                ".fiber/extensions/opencode/skills/x/SKILL.md",
                ".fiber/extensions/opencode/skills",
            ),
            (".fiber/credentials/mcp/server", ".fiber/credentials/mcp"),
        ] {
            home.write(item, "{}");
            let named = home.0.join(if named.is_empty() { item } else { named });
            assert_eq!(home.refusal(), not_allowed(&named));
            match named.is_dir() {
                true => fs::remove_dir_all(named).unwrap(),
                false => fs::remove_file(named).unwrap(),
            }
        }
        // A link is not what it points at.
        let link = home.0.join(".fiber/logs");
        std::os::unix::fs::symlink("/tmp", &link).unwrap();
        assert_eq!(home.refusal(), not_allowed(&link));
    }

    #[test]
    fn fiber_protected_paths_folder_is_accepted() {
        let home = Home::new("protected-paths");
        for file in ["active.lock", "baseline.json", "baseline.lock"] {
            home.write(&format!(".fiber/projects/p/protected-paths/{file}"), "");
        }
        assert_eq!(check(&home.0, MODEL), Ok(()));
        home.write(".fiber/projects/p/protected-paths/unexpected", "");
        assert_eq!(
            home.refusal(),
            not_allowed(&home.0.join(".fiber/projects/p/protected-paths/unexpected"))
        );
    }

    #[test]
    fn doctors_check_passes_a_hub_that_answers_and_refuses_a_stale_socket() {
        let home = Home::new("answers");
        let said = || crate::fiber::check_role_home(&home.0, MODEL);
        // The home's listener is gone and its socket file stayed.
        let error = said().unwrap_err();
        assert!(error.contains("no Fiber hub answers"), "{error}");
        let socket = home.0.join(".fiber/run/hub");
        fs::remove_file(&socket).unwrap();
        let _hub = UnixListener::bind(&socket).unwrap();
        assert_eq!(said(), Ok(()));
    }

    #[test]
    fn only_the_settings_a_role_needs_are_accepted() {
        let home = Home::new("settings");
        let said = |config: &str| {
            home.write(".fiber/config.json", config);
            check(&home.0, MODEL)
        };
        let clean = r#"{"reviewer":{"enabled":true,"model":"p/m","context":["a rule"]},
            "sandbox":{"enabled":true},
            "providers":{"opencode-go":{"credential":"label","reviewer_model":"m"}}}"#;
        assert_eq!(said(clean), Ok(()));
        for (config, setting) in [
            (
                r#"{"reviewer":{"enabled":false}}"#,
                "turns the reviewer off: reviewer.enabled",
            ),
            (
                r#"{"sandbox":{"enabled":false}}"#,
                "turns the sandbox off: sandbox.enabled",
            ),
            (
                r#"{"sandbox":{"allow_write":["/secret"]}}"#,
                "may not set sandbox.allow_write",
            ),
            (r#"{"model":"secret"}"#, "may not set model"),
            (
                r#"{"mcp":{"servers":{"mail":{"command":"secret"}}}}"#,
                "may not set mcp.servers.mail",
            ),
            (
                r#"{"providers":{"codex":{"credential":"secret"}}}"#,
                "may not set providers.codex",
            ),
            (
                r#"{"providers":{"opencode-go":{"credentials":{"secret":{}}}}}"#,
                "may not set providers.opencode-go.credentials",
            ),
            ("secret", "config.json: it is not a JSON object"),
        ] {
            let error = said(config).unwrap_err();
            assert!(error.contains(setting), "{error}");
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn a_missing_hub_login_or_extension_and_an_unreadable_home_each_say_so() {
        let home = Home::new("missing");
        let fiber = home.0.join(".fiber");
        fs::remove_file(fiber.join("run/hub")).unwrap();
        assert!(home.refusal().contains("no Fiber hub"));
        fs::remove_file(fiber.join("credentials/opencode/label")).unwrap();
        assert!(home.refusal().contains("no Fiber login for opencode-go"));
        fs::remove_dir_all(fiber.join("extensions/opencode")).unwrap();
        assert!(
            home.refusal()
                .contains("lacks the extension for the provider opencode-go")
        );
        // Root reads any folder, so this part proves nothing there.
        // SAFETY: geteuid cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            fs::set_permissions(&fiber, fs::Permissions::from_mode(0o000)).unwrap();
            let error = home.refusal();
            fs::set_permissions(&fiber, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(
                error.contains("cannot check the role's Fiber home"),
                "{error}"
            );
        }
        fs::remove_dir_all(&fiber).unwrap();
        assert!(
            home.refusal()
                .contains("cannot check the role's Fiber home")
        );
    }
}
