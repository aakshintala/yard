//! `yard skill` (`docs/design/skills.md`): search the pack, print a skill,
//! or write its folder.
//!
//! Holds: what the commands print, the notice when a role's output cap would
//! cut a skill, and the client's write of `--out`. The client asks for the
//! list of files, then each one with `skill read`; `yardd` never opens a
//! path a caller names. What the pack holds belongs to `src/skills.rs`.

use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use serde_json::json;

use super::{CliError, Command, Output, SkillCommand, escape};
use crate::config::Config;
use crate::skills::{Index, Pack, Pin, SKILL_FILE, Skill, SkillFile, State};
use crate::store::cards::when_words;
use crate::types::Timestamp;

/// What `briefs/activation.md` says a role's command output is cut at.
const ROLE_OUTPUT_CHARS: u64 = 8_000;

/// The characters of output `role` gets from one command.
pub(crate) fn output_cap(config: &Config, role: &str) -> u64 {
    config
        .roles
        .as_ref()
        .and_then(|roles| roles.get(role))
        .and_then(|role| role.command_output_max_chars)
        .unwrap_or(ROLE_OUTPUT_CHARS)
}

/// Run a `yard skill` command on the pack as last read. `cap` is the caller's
/// output cap, if it has one. With `pin`, a job's, the pack is what that job
/// was given: its skills at its version.
#[inline(never)]
pub(crate) fn skill_command(
    command: &SkillCommand,
    config: &Config,
    now: Timestamp,
    cap: Option<u64>,
    pin: Option<&Pin>,
) -> Result<Output, CliError> {
    // A run started without a pack keeps that absence on later reads.
    if pin.is_some_and(|pin| pin.repo.is_empty()) {
        return Err(CliError::Usage(
            "the skills pack is not set up: the config has no [skills]".to_string(),
        ));
    }
    // A pin names its own pack, which `[skills]` may have left since.
    let pack = match pin {
        Some(pin) => Pack::at(config, &pin.repo),
        None => Pack::of(config).ok_or_else(|| {
            CliError::Usage("the skills pack is not set up: the config has no [skills]".to_string())
        })?,
    };
    let mut state = pack.state();
    if let Some(pin) = pin {
        // An activation pinned before the first fetch must not see a later
        // version, or report an empty pack as a successfully read version.
        state.index = (!pin.version.is_empty()).then(|| pin.index());
        state.failing = None;
    }
    let Some(index) = &state.index else {
        return Err(CliError::Usage(format!(
            "the skills pack {} has not been read yet{}",
            pack.repo,
            match &state.failing {
                Some(failing) => format!(": {}", failing.why),
                None => "; try again in a minute".to_string(),
            }
        )));
    };
    match command {
        SkillCommand::List { words } => list(&pack, &state, index, words, now),
        SkillCommand::Show { out: Some(_), .. } => Err(CliError::Usage(
            "--out asks yardd for the files: run it without --direct".to_string(),
        )),
        SkillCommand::Show {
            name,
            file: None,
            out: None,
        } => show(&pack, index, named(index, name)?, cap),
        SkillCommand::Show {
            name,
            file: Some(path),
            out: None,
        } => {
            let skill = named(index, name)?;
            let file = file_of(skill, path)?;
            let text = text_of(&pack, skill, file)?;
            let notice = cut(&text, cap, skill);
            let mut output = Output::raw(
                json!({ "name": name, "version": index.version, "path": file.path, "text": text }),
                text,
            )?;
            output.notes.extend(notice);
            Ok(output)
        }
        SkillCommand::Read { name, path, at } => {
            if *at != index.version {
                return Err(CliError::Usage(
                    "the pack has a new version since the command began: run it again".to_string(),
                ));
            }
            let file = file_of(named(index, name)?, path)?;
            let bytes = pack.bytes(file).map_err(CliError::Service)?;
            let bytes = base64().encode(bytes);
            Output::new(json!({ "bytes": bytes }), String::new())
        }
    }
}

fn base64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn list(
    pack: &Pack,
    state: &State,
    index: &Index,
    words: &[String],
    now: Timestamp,
) -> Result<Output, CliError> {
    let found = index.search(words);
    let mut lines = vec![format!("{} at version {}", pack.repo, index.version)];
    if let Some(failing) = &state.failing {
        let read = state.read_at.map(|at| when_words(at, now));
        lines.push(format!(
            "The last read failed, so this is what was read at {}. It said: {}",
            read.unwrap_or_else(|| "an unknown time".to_string()),
            escape(&failing.why)
        ));
    }
    lines.extend(found.iter().map(|skill| {
        format!(
            "{}\t{} bytes\t{}",
            escape(&skill.name),
            skill.size,
            escape(&skill.description)
        )
    }));
    if found.is_empty() {
        lines.push(match words.is_empty() {
            true => "The pack has no skills.".to_string(),
            false => format!("No skill's name or description holds: {}", words.join(" ")),
        });
    }
    lines.extend(index.problems.iter().map(|left_out| {
        format!(
            "problem: {} is left out: {}",
            escape(&left_out.folder),
            escape(&left_out.problem)
        )
    }));
    let skills: Vec<_> = found
        .iter()
        .map(|skill| {
            json!({ "name": skill.name, "description": skill.description, "size": skill.size })
        })
        .collect();
    let value = json!({
        "repo": pack.repo,
        "version": index.version,
        "read_at": state.read_at,
        "failing": state.failing,
        "skills": skills,
        "problems": index.problems,
    });
    Output::new(value, lines.join("\n"))
}

fn show(pack: &Pack, index: &Index, skill: &Skill, cap: Option<u64>) -> Result<Output, CliError> {
    let body = text_of(pack, skill, file_of(skill, SKILL_FILE)?)?;
    let mut text = body.clone();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("\n{} at version {}", skill.name, index.version));
    let others: Vec<_> = skill
        .files
        .iter()
        .filter(|f| f.path != SKILL_FILE)
        .collect();
    if !others.is_empty() {
        text.push_str(&format!(
            "\nOther files (`yard skill show {} --file <path>`):",
            skill.name
        ));
    }
    for file in others {
        text.push_str(&match file.withheld() {
            Some(why) => format!("\n- {}: not served, {why}", escape(&file.path)),
            None => format!("\n- {}, {} bytes", escape(&file.path), file.size),
        });
    }
    let notice = cut(&text, cap, skill);
    // The first line, since the end is what a cut takes.
    if let Some(notice) = &notice {
        text = format!("{notice}\n\n{text}");
    }
    let files: Vec<_> = skill
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "mode": file.mode,
                "size": file.size,
                "withheld": file.withheld(),
            })
        })
        .collect();
    let value = json!({
        "name": skill.name,
        "version": index.version,
        "notice": notice,
        "text": body,
        "files": files,
    });
    Output::new(value, text)
}

/// What to say when `text` is over the caller's output cap.
fn cut(text: &str, cap: Option<u64>, skill: &Skill) -> Option<String> {
    let chars = text.chars().count() as u64;
    let cap = cap.filter(|cap| chars > *cap)?;
    Some(format!(
        "This is {chars} characters and your output is cut at {cap}: to read all of it, run \
         `yard skill show {} --out <new dir>` and read the files there.",
        skill.name
    ))
}

fn named<'a>(index: &'a Index, name: &str) -> Result<&'a Skill, CliError> {
    index.skill(name).ok_or_else(|| {
        let nearest = index.nearest(name);
        CliError::Usage(match nearest.is_empty() {
            true => format!("no skill is named {name:?}: the pack has none"),
            false => format!(
                "no skill is named {name:?}; the closest are: {}",
                nearest.join(", ")
            ),
        })
    })
}

/// The file at `path` of `skill`, when its bytes may be handed over.
fn file_of<'a>(skill: &'a Skill, path: &str) -> Result<&'a SkillFile, CliError> {
    let file = skill.files.iter().find(|file| file.path == path);
    let file = file.ok_or_else(|| {
        CliError::Usage(format!(
            "{} has no file {path:?}: `yard skill show {}` lists them",
            skill.name, skill.name
        ))
    })?;
    match file.withheld() {
        Some(why) => Err(CliError::Usage(format!(
            "{path} is not served: it is {why}"
        ))),
        None => Ok(file),
    }
}

fn text_of(pack: &Pack, skill: &Skill, file: &SkillFile) -> Result<String, CliError> {
    let bytes = pack.bytes(file).map_err(CliError::Service)?;
    String::from_utf8(bytes).map_err(|_| {
        CliError::Usage(format!(
            "{} is not text: `yard skill show {} --out <new dir>` writes it",
            file.path, skill.name
        ))
    })
}

/// `yard skill show <name> --out <dir>`: write the skill's folder to `out`,
/// which must not exist. A failure leaves nothing there.
pub(crate) fn save(
    name: &str,
    out: &Path,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    let refused = |path: &Path, error| CliError::Usage(format!("{}: {error}", path.display()));
    if out.symlink_metadata().is_ok() {
        return Err(CliError::Usage(format!(
            "{} exists: name a new directory",
            out.display()
        )));
    }
    let command = |command| Command::Skill { command };
    let shown = ask(
        command(SkillCommand::Show {
            name: name.to_string(),
            file: None,
            out: None,
        }),
        String::new(),
    )?;
    let version = shown.value["version"].as_str().unwrap_or_default();
    let mut notes = Vec::new();
    let mut files: Vec<(PathBuf, u32, Vec<u8>)> = Vec::new();
    for file in shown.value["files"].as_array().into_iter().flatten() {
        let path = file["path"].as_str().unwrap_or_default();
        if let Some(why) = file["withheld"].as_str() {
            notes.push(format!("{path} was not written: it is {why}"));
            continue;
        }
        if !Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(CliError::Service(format!("{path:?} leaves the folder")));
        }
        let read = ask(
            command(SkillCommand::Read {
                name: name.to_string(),
                path: path.to_string(),
                at: version.to_string(),
            }),
            String::new(),
        )?;
        let bytes = base64()
            .decode(read.value["bytes"].as_str().unwrap_or_default())
            .map_err(|error| CliError::Service(format!("{path}: {error}")))?;
        let mode = match file["mode"].as_str() {
            Some("100755") => 0o755,
            _ => 0o644,
        };
        files.push((out.join(path), mode, bytes));
    }
    // Fails when something took the name meanwhile.
    std::fs::create_dir(out).map_err(|error| refused(out, error))?;
    for (path, mode, bytes) in &files {
        if let Err(error) = write_new(path, *mode, bytes) {
            let _ = std::fs::remove_dir_all(out);
            return Err(refused(path, error));
        }
    }
    let text = format!(
        "{name} at version {version}: {} files in {}",
        files.len(),
        out.display()
    );
    let value = json!({ "name": name, "version": version, "files": files.len(), "out": out });
    let mut output = Output::new(value, text)?;
    output.notes = notes;
    Ok(output)
}

fn write_new(path: &Path, mode: u32, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?
        .write_all(bytes)
}
